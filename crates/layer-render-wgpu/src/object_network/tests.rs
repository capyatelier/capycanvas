use super::answer::{AnswerStep, DecodeRequest, DecodedMasks, PreviousMask, PromptPoint, build_answer_steps};
use super::reading::{Reading, ReadingJob, preprocess_dst_range, push_neural_steps, scaled_valid_extent};
use super::steps::{ACT_NONE, Builder, Dispatch, PipeKey, RES_NONE, pipelines};
use super::weights::{FORMAT_VERSION, MAGIC, TensorMap, Weights};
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
    let side = layer_render::OUTLINE_MAP_SIDE;
    let eb = pipelines(&r.device).elem_bytes();
    let mut steps = VecDeque::new();
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, eb), side, [side; 2], false, [side, side]).unwrap();
    steps.extend(build_answer_steps(&weights.tensors, side, [side; 2], 1, eb, Some(0), true).unwrap());
    steps.extend(build_answer_steps(&weights.tensors, side, [side; 2], 1, eb, None, false).unwrap());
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
    assert!(img_size >= 16 && img_size.is_multiple_of(16));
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

fn make_from_normalized(r: &mut WgpuRasterizer, weights: Arc<Weights>, side: u32, region: [u32; 4], x_pad: &[f32]) -> Box<ReadingJob> {
    prepare_keys(r, &[PipeKey::MaskInPack]);
    let job = ReadingJob::new(&r.device, weights, side, r.artwork_revision, region, None, None).unwrap();
    let bytes: Vec<u8> = x_pad.iter().flat_map(|v| v.to_le_bytes()).collect();
    let src_buf = r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("object network test x_pad"),
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE,
    });
    let mut encoder = CommandEncoder::new(&r.device, &Default::default());
    let pix = side * side;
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
    Box::new(job)
}

fn run_reading_job(r: &mut WgpuRasterizer, mut job: Box<ReadingJob>) -> (Box<Reading>, usize) {
    let mut calls = 0usize;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { let _ = tx.send(()); });
    loop {
        let (next, outcome) = r.step_reading_job(job, crate::compile::Class::Visible, "object network test reading");
        match outcome.unwrap() {
            Some(submission) => {
                let _ = r.device.wait_queue();
                return (next.finish(submission), calls);
            }
            None => {
                job = next;
                calls += 1;
                assert!(std::time::Instant::now() < deadline, "object reading timed out after {calls} calls");
                r.compilation.drive();
                if job.run.saturated() {
                    let _ = r.device.on_next_completion(&wake);
                    let _ = rx.recv_timeout(std::time::Duration::from_millis(2));
                }
            }
        }
    }
}

fn run_answer(r: &mut WgpuRasterizer, reading: &Reading, request: &DecodeRequest<'_>) -> Result<DecodedMasks, GpuRasterError> {
    let mut job = r.begin_answer_for_reading(reading, request, None)?;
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

    let job = make_from_normalized(&mut r, weights.clone(), fixture.img_size, [0, 0, fixture.w, fixture.h], &fixture.x_pad);
    let (reading, chunks) = run_reading_job(&mut r, job);
    assert_eq!(reading.valid, [fixture.ww, fixture.hh]);

    let emb_gpu = read_activations(&r, &reading.emb);
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);

    let dec1_none = run_answer(&mut r, &reading, &DecodeRequest {
        points: &fixture.pts, marks: None, previous_mask: None,
    }).unwrap();
    let m1_none = read_f32s(&r, &dec1_none.masks);
    let s1_none = read_f32s(&r, &dec1_none.scores);

    let dec1_neg = run_answer(&mut r, &reading, &DecodeRequest {
        points: &fixture.pts,
        marks: Some(&zero_marks_buf),
        previous_mask: Some(PreviousMask { buffer: &prev_empty_buf, index: 0 }),
    }).unwrap();
    let m1_neg = read_f32s(&r, &dec1_neg.masks);
    let empty_rule_diff = max_abs_diff(&m1_none, &m1_neg);
    assert!(empty_rule_diff < 1e-3, "all-negative previous mask diverged from None by {empty_rule_diff}");

    let dec2 = run_answer(&mut r, &reading, &DecodeRequest {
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
        reading.encoder_passes, dec1_none.passes, dec2.passes,
        reading.peak_bytes as f64 / (1024.0 * 1024.0),
        reading.retained_bytes() as f64 / (1024.0 * 1024.0),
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
    let frame = r.artwork_frame.clone().unwrap();
    let job = Box::new(ReadingJob::new(&r.device, weights.clone(), layer_render::OUTLINE_MAP_SIDE, r.artwork_revision, [0, 0, fixture.w, fixture.h], None, Some(frame)).unwrap());
    let running_bytes = job.storage_bytes();
    let expected_retained = job.retained_bytes;
    assert!(running_bytes > expected_retained);
    assert!(running_bytes >= 28 << 20);

    let (reading, chunks) = run_reading_job(&mut r, job);
    assert!(chunks >= 1);
    assert_eq!(reading.retained_bytes(), expected_retained);
    assert!(expected_retained <= 12 << 20);

    let emb_gpu = read_activations(&r, &reading.emb);
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);
    let dec = run_answer(&mut r, &reading, &DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    let m1_gpu = read_f32s(&r, &dec.masks);
    let agree1 = mask_sign_agree(&m1_gpu, &fixture.masks1);
    eprintln!(
        "Composed region ({}x{} -> {}, f16={}): chunks={chunks} emb_max_diff={emb_diff:.6} mask1_sign={:.3}% retained_mib={:.2}",
        fixture.w, fixture.h, fixture.img_size, pipelines(&r.device).use_f16,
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
    let dec_chain = run_answer(&mut r, &reading, &DecodeRequest {
        points: &fixture.pts,
        marks: Some(&marks_buf),
        previous_mask: Some(PreviousMask { buffer: &prev_buf, index: 0 }),
    }).unwrap();
    let m2_gpu = read_f32s(&r, &dec_chain.masks);
    let agree2 = mask_sign_agree(&m2_gpu, &fixture.masks2);
    assert!(agree2 >= 0.999, "chained prev-mask+marks sign agreement {:.3}%", agree2 * 100.0);

    let job_to_cancel = r.begin_answer_for_reading(&reading, &DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }, None).unwrap();
    assert!(job_to_cancel.storage_bytes() > 0);
    let AnswerStep::Running(job_to_cancel) = r.step_object_answer(job_to_cancel).unwrap() else {
        panic!("expected answer job to take more than one step");
    };
    drop(job_to_cancel);

    let (before_resolved, _, _) = r.resolve_snap_frame(&layer_render::RegionSource::Composite).unwrap();
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [10, 20, 30, 255]));
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    let (after_resolved, _, _) = r.resolve_snap_frame(&layer_render::RegionSource::Composite).unwrap();
    assert!(!crate::region_requests::same_region_source(&r, &before_resolved, &after_resolved));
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
    let frame = r.artwork_frame.clone().unwrap();
    let job = Box::new(ReadingJob::new(&r.device, weights, layer_render::OUTLINE_MAP_SIDE, r.artwork_revision, [0, 0, extent[0], extent[1]], None, Some(frame)).unwrap());
    let (reading, _) = run_reading_job(&mut r, job);

    let pts = [
        PromptPoint { x: 64.0, y: 48.0, label: 1 },
        PromptPoint { x: 16.0, y: 12.0, label: 0 },
    ];
    let job = r.begin_answer_for_reading(&reading, &DecodeRequest { points: &pts, marks: None, previous_mask: None }, None).unwrap();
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
    assert_eq!(masks.size, layer_render::look_cells(extent[0], extent[1], layer_render::OUTLINE_MAP_SIDE));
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

    let side = layer_render::OUTLINE_MAP_SIDE;
    let [ww, hh] = scaled_valid_extent(src_w, src_h, side);
    assert_eq!(ww, side);
    assert!(hh < side);

    let eb = pipes.elem_bytes();
    let buf_a = buffer(&r.device, u64::from(side) * u64::from(side) * 16, "area a");
    let buf_b = buffer(&r.device, u64::from(side) * u64::from(side) * 4 * eb, "area b");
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
                size: [side, ww, hh, src_w | (src_h << 16)],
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
            params: Params { size: [side, ww, hh, side << 16], ..Default::default() },
            inputs: [Some(&buf_a), None, None],
            output: &buf_b,
            texture: None,
            groups: [side.div_ceil(8), side.div_ceil(8)],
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
    for &(dx, dy) in &[(0u32, 0u32), (150, 75), (383, 180), (side - 1, hh - 1), (400, hh + 10)] {
        let base = ((dy * side + dx) * 4) as usize;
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
    let job = make_from_normalized(&mut r, weights, fixture.img_size, [0, 0, fixture.w, fixture.h], &fixture.x_pad);
    let (reading, _) = run_reading_job(&mut r, job);
    let emb_gpu = read_activations(&r, &reading.emb);
    let emb_diff = max_abs_diff(&emb_gpu, &fixture.emb);
    let dec1 = run_answer(&mut r, &reading, &DecodeRequest { points: &fixture.pts, marks: None, previous_mask: None }).unwrap();
    let m1 = read_f32s(&r, &dec1.masks);
    let s1 = read_f32s(&r, &dec1.scores);
    let agree1 = mask_sign_agree(&m1, &fixture.masks1);
    let score1_diff = max_abs_diff(&s1, &fixture.scores1);
    eprintln!(
        "F32 fallback Q4: retained_mib={:.2} emb_max_diff={emb_diff:.6} mask1_sign={:.3}% score1_diff={score1_diff:.6}",
        reading.retained_bytes() as f64 / (1024.0 * 1024.0), agree1 * 100.0,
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

    let frame = r.artwork_frame.clone().unwrap();
    let job = Box::new(ReadingJob::new(&r.device, weights, layer_render::OUTLINE_MAP_SIDE, r.artwork_revision, [0, 0, extent[0], extent[1]], None, Some(frame)).unwrap());
    let tc = std::time::Instant::now();
    let (job, outcome) = r.step_reading_job(job, crate::compile::Class::Visible, "cold compile test");
    assert!(outcome.unwrap().is_none());
    assert!(tc.elapsed().as_secs_f64() * 1e6 < 20_000.0);
    let (reading, _) = run_reading_job(&mut r, job);

    let pts = [PromptPoint { x: 64.0, y: 48.0, label: 1 }];
    let mut job = r.begin_answer_for_reading(&reading, &DecodeRequest { points: &pts, marks: None, previous_mask: None }, None).unwrap();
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
    let side = layer_render::OUTLINE_MAP_SIDE;
    let eb = pipelines(&r.device).elem_bytes();
    let mut steps = VecDeque::new();
    let dims = [fixture.ww.next_multiple_of(16), fixture.hh.next_multiple_of(16)];
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, eb), side, dims, true, [fixture.ww, fixture.hh]).unwrap();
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
    let pix = side * side;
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
    assert_eq!(r.look_storage_bytes(), 0);

    r.prepare_outline_map(None);
    let look_req = layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 64., y: 48., adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let look = drive_look(&mut r, &look_req);
    assert!(look.guesses.is_some());
    let reading_bytes = r.look_storage_bytes();
    assert!(reading_bytes > 0);

    let crop_wish = layer_render::OutlineMapWish { source: source.clone(), region: [8, 8, 112, 80], paused: false };
    let (_after_map, peak_after) = drive_outline_map(&mut r, &doc, extent, &crop_wish);
    assert!(peak_after > 0);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert_eq!(r.look_storage_bytes(), reading_bytes);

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
    assert_eq!(r.look_storage_bytes(), reading_bytes);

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

    let old_look = drive_look(&mut r_old, &look_req);
    assert!(old_look.guesses.is_some());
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
    while r.network_work.outline_ready.is_none() {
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
    while r.network_work.outline_done.is_none() {
        assert!(std::time::Instant::now() < deadline, "timed out reaching refused outline tile");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.wait_queue();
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
    let look_req = layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 64., y: 48., adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let first_look = drive_look(&mut r, &look_req);
    assert!(first_look.guesses.is_some());
    let reading_bytes = r.look_storage_bytes();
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
    assert_eq!(r.look_storage_bytes(), reading_bytes);
    assert!(
        r.snap_selection_available(extent),
        "OutlinePack failure must not disable Paint selection or color snapping"
    );
    let second_look = drive_look(&mut r, &layer_render::LookRequest { id: 2, ..look_req });
    assert!(second_look.guesses.is_some());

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

    let dims = scaled_valid_extent(extent[0], extent[1], layer_render::OUTLINE_MAP_SIDE).map(|n| n.next_multiple_of(16));
    let sizes = super::reading::ReadingSizes::for_elem(pipelines(&r.device).elem_bytes(), dims);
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

    drop(pressure);
    let wish2 = layer_render::OutlineMapWish {
        source,
        region: [4, 4, 120, 88],
        paused: false,
    };
    r.prepare_outline_map(Some(&wish2));
    r.step_object_prefetch().unwrap();
    assert!(r.outline_map_storage_bytes() > 0, "with room restored, outline map allocates");
    assert!(!r.network_work_in_flight(), "first step before OutlinePack compiles submits nothing");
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
            &r.network_work.active,
            Some(super::reading::ActiveJob::Outline {
                state: super::reading::OutlineState::Running(job),
                ..
            }) if job.completed_passes > 1
        );
        if on_neural {
            break;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let (finish, held) = std::sync::mpsc::channel::<()>();
    let (entered, ready) = std::sync::mpsc::channel();
    r.device.retirement_handle().run(move || {
        let _ = entered.send(());
        let _ = held.recv_timeout(crate::READBACK_TIMEOUT);
    });
    ready.recv_timeout(std::time::Duration::from_secs(2)).unwrap();
    while !r.network_work_in_flight() {
        assert!(std::time::Instant::now() < deadline, "outline map submitted nothing while completions were held");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
    }
    r.prepare_outline_map(None);
    assert_eq!(r.outline_map_storage_bytes(), 0);
    assert!(
        budget.snapshot().reserved_bytes >= required,
        "cancelling with GPU work outstanding must hold its reservation until completion, got {}",
        budget.snapshot().reserved_bytes
    );
    drop(finish);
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
            &r.network_work.active,
            Some(super::reading::ActiveJob::Outline { state: super::reading::OutlineState::Readback(..), .. })
        ) {
            break;
        }
        r.compilation.drive();
        if !r.object_prefetch_runnable() {
            let _ = r.device.poll(wgpu::PollType::Poll);
        }
    }
    let reserved_in_readback = budget.snapshot().reserved_bytes;
    let arrived_early = r.network_work_readback_ready();
    assert!(
        arrived_early || reserved_in_readback >= required,
        "readback must keep reservation counted until mapping ends, got {reserved_in_readback}"
    );
    let _ = r.device.wait_queue();
    let finish_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !r.network_work_readback_ready() {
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
    let dims = scaled_valid_extent(extent[0], extent[1], layer_render::OUTLINE_MAP_SIDE).map(|n| n.next_multiple_of(16));
    let sizes = super::reading::ReadingSizes::for_elem(pipelines(&r.device).elem_bytes(), dims);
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
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    r.prepare_outline_map(Some(&wish_a));
    loop {
        assert!(std::time::Instant::now() < deadline, "wish A never submitted neural compute");
        r.step_object_prefetch().unwrap();
        let on_neural = matches!(
            &r.network_work.active,
            Some(super::reading::ActiveJob::Outline {
                state: super::reading::OutlineState::Running(job),
                ..
            }) if job.completed_passes > 1
        );
        if on_neural && r.network_work_in_flight() {
            if r.outline_map_outstanding() == Some(crate::frame_demand::Outstanding::Runnable) {
                r.step_object_prefetch().unwrap();
            }
            break;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }

    let Some(super::reading::ActiveJob::Outline { state: super::reading::OutlineState::Running(job), .. }) = &r.network_work.active else { panic!("wish A is not running") };
    let retiring = job.reservation.clone();
    r.prepare_outline_map(Some(&wish_b));
    assert_eq!(
        r.outline_map_outstanding(),
        Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Gpu)),
        "new wish while cancelled job still holds reservation must wait on GPU"
    );
    assert!(
        r.network_work_in_flight(),
        "retiring cancelled outline map reservation must count as in flight"
    );
    assert_eq!(
        r.host_frame_demand(),
        layer_render::FrameDemand::Wait,
        "retiring cancelled outline map reservation must not demand host frames"
    );
    r.step_object_prefetch().unwrap();
    assert!(
        r.network_work.outline_done.is_none(),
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
            while !r.network_work_in_flight() || r.outline_map_storage_bytes() == 0 || r.outline_map_storage_bytes() > 1024 * 1024 {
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
        assert!(r.network_work.outline_wish.is_none(), "{mode}: device loss must drop the wish");

        r.prepare_outline_map(Some(&wish));
        assert!(r.network_work.outline_wish.is_none(), "{mode}: lost device must ignore new wishes");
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

    let running_cursor = |r: &WgpuRasterizer| match &r.network_work.active {
        Some(super::reading::ActiveJob::Outline { state: super::reading::OutlineState::Running(job), .. }) => Some(job.completed_passes),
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
        while r.network_work.outline_done.is_none() {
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
    assert!(r.network_work.active.is_none() && r.network_work.outline_done.is_none(), "a wish waiting for a resized frame must not become Done");
    assert_eq!(r.outline_map_storage_bytes(), 0);

    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(resized.scene(), enlarged) }).unwrap();
    let _ = r.device.wait_queue();
    assert!(
        r.outline_map_outstanding().is_some() || r.network_work.outline_ready.is_some(),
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
        r.network_work.outline_done.is_some(),
        "real out-of-bounds refusal with matching canvas size must stay Done"
    );
    assert_eq!(r.outline_map_outstanding(), None);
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
    while r.network_work.outline_ready.is_none() {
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
    assert!(r.network_work.outline_ready.is_none());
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

const LOOK_REF_BIN: &[u8] = include_bytes!("../fixtures/look_ref.bin");

fn make_look_scene_doc() -> (layer_core::Document, [u32; 2]) {
    let extent = [440u32, 320u32];
    let mut doc = paint_document(extent, "look ref scene");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let (xi, yi) = (x as i64, y as i64);
            let mut px = [(55 + x / 4) as u8, (85 + y / 4) as u8, (135 + ((x ^ y) & 15)) as u8, 255];
            if (xi - 170).pow(2) + (yi - 140).pow(2) <= 68i64.pow(2) { px = [215, 95, 65, 255]; }
            if ((xi - 310) * 48).pow(2) + ((yi - 195) * 75).pow(2) <= (75i64 * 48).pow(2) { px = [225, 190, 55, 255]; }
            if (45..135).contains(&x) && (185..285).contains(&y) { px = [45, 185, 155, 255]; }
            px
        }),
    );
    (doc, extent)
}

fn make_look_prev_selection() -> Arc<layer_core::Selection> {
    let (w, h) = (440u32, 320u32);
    let stride = w.div_ceil(4);
    let mut words = vec![0u32; (stride * h) as usize];
    let mut bounds = [w, h, 0u32, 0u32];
    for y in 0..h {
        for x in 0..w {
            let (xi, yi) = (x as i64, y as i64);
            let inside = (xi - 170).pow(2) + (yi - 140).pow(2) <= 50i64.pow(2)
                || ((60..120).contains(&x) && (195..270).contains(&y));
            if inside {
                words[(y * stride + x / 4) as usize] |= 255u32 << ((x % 4) * 8);
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(y);
                bounds[2] = bounds[2].max(x + 1);
                bounds[3] = bounds[3].max(y + 1);
            }
        }
    }
    Arc::new(layer_core::Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes([w, h], bounds, words).unwrap(),
    )))
}

#[test]
fn a_look_builds_its_shaders_while_the_pen_moves() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    r.prepare_look(Some(&layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [40, 20, 280, 280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: Some(make_look_prev_selection()),
    }));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while r.take_look().is_none() {
        assert!(std::time::Instant::now() < deadline, "the look waits for a quiet pen");
        r.compilation.input();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn drive_look(r: &mut WgpuRasterizer, req: &layer_render::LookRequest) -> layer_render::Look {
    use layer_render::CanvasRenderer;
    r.prepare_look(Some(req));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            crate::test_support::complete(r);
            return look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn look_matches_pytorch_reference_across_sides_shapes_and_offsets() {
    use layer_render::CanvasRenderer;
    let data = LOOK_REF_BIN;
    assert_eq!(&data[..4], b"CMLK");
    let mut off = 4usize;
    let take_u32 = |off: &mut usize| -> u32 {
        let v = u32::from_le_bytes(data[*off..*off + 4].try_into().unwrap());
        *off += 4;
        v
    };
    let take_f32 = |off: &mut usize| -> f32 { f32::from_bits(take_u32(off)) };
    let take_f16s = |off: &mut usize, count: usize| -> Vec<f32> {
        let end = *off + count * 2;
        let out = data[*off..end]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(|b| f16_to_f32(u16::from_le_bytes(b)))
            .collect();
        *off = end;
        out
    };
    assert_eq!(take_u32(&mut off), 1);
    let n_cases = take_u32(&mut off) as usize;
    assert_eq!(n_cases, 3);

    let (doc, extent) = make_look_scene_doc();
    let prev_sel = make_look_prev_selection();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };

    for case_idx in 0..n_cases {
        let side = take_u32(&mut off);
        let region = [take_u32(&mut off), take_u32(&mut off), take_u32(&mut off), take_u32(&mut off)];
        let valid = [take_u32(&mut off), take_u32(&mut off)];
        let has_prev = take_u32(&mut off) != 0;
        let n_pts = take_u32(&mut off) as usize;
        let n_discs = take_u32(&mut off) as usize;
        let mut points = Vec::with_capacity(n_pts);
        for _ in 0..n_pts {
            let x = take_f32(&mut off);
            let y = take_f32(&mut off);
            let adding = take_u32(&mut off) != 0;
            points.push(layer_render::SnapPoint { x, y, adding });
        }
        let [w4, h4] = layer_render::look_cells(region[2], region[3], side).map(|n| n as usize);
        let mut marks = vec![[0.0f32; 2]; w4 * h4];
        for _ in 0..n_discs {
            let (cx, cy, rad, ch) = (take_u32(&mut off) as i64, take_u32(&mut off) as i64, take_u32(&mut off) as i64, take_u32(&mut off) as usize);
            for y in 0..valid[1] as i64 {
                for x in 0..valid[0] as i64 {
                    if (x - cx).pow(2) + (y - cy).pow(2) <= rad.pow(2) {
                        marks[y as usize * w4 + x as usize][ch] = 1.0;
                        marks[y as usize * w4 + x as usize][1 - ch] = 0.0;
                    }
                }
            }
        }
        let ref_ratings = [take_f32(&mut off), take_f32(&mut off), take_f32(&mut off), take_f32(&mut off)];
        let plane = (valid[0] * valid[1]) as usize;
        let ref_guesses = take_f16s(&mut off, 4 * plane);
        let ref_prev = has_prev.then(|| take_f16s(&mut off, plane));

        let req = layer_render::LookRequest {
            id: case_idx as u64 + 1,
            stroke: case_idx as u64 + 1,
            source: source.clone(),
            region,
            side,
            points: Arc::from(points),
            marks: Arc::from(marks),
            previous: has_prev.then(|| prev_sel.clone()),
        };
        let look = drive_look(&mut r, &req);
        let reading = &r.network_work.look_readings.last().unwrap().reading;
        assert_eq!(reading.dims, [w4 as u32 * 4, h4 as u32 * 4]);
        if region[2] != region[3] {
            assert!(reading.retained_bytes() < super::reading::ReadingSizes::for_elem(pipelines(&r.device).elem_bytes(), [side, side]).retained());
        }
        assert_eq!(look.id, req.id);
        assert_eq!(look.region, region);
        assert_eq!(look.side, side);
        assert_eq!(look.valid, valid);
        let gpu_guesses = look.guesses.as_deref().expect("look produced guesses");
        assert_eq!(gpu_guesses.len(), 4 * plane);
        for g in 0..4 {
            assert_eq!(look.guess(g).unwrap().len(), plane);
        }
        assert!(look.guess(4).is_none());

        let mae: f64 = gpu_guesses.iter().zip(&ref_guesses).map(|(g, r)| (g - r).abs() as f64).sum::<f64>() / gpu_guesses.len() as f64;
        let rating_diff = max_abs_diff(&look.ratings, &ref_ratings);
        if let Some(ref_prev) = ref_prev {
            let gpu_prev = look.previous.as_deref().expect("look returned shrunk previous");
            assert_eq!(gpu_prev.len(), plane);
            let prev_diff = max_abs_diff(gpu_prev, &ref_prev);
            assert!(prev_diff <= 1e-2, "case {case_idx} side={side} prev_diff={prev_diff}");
        } else {
            assert!(look.previous.is_none());
        }
        assert!(rating_diff <= 1e-2, "case {case_idx} side={side} rating_diff={rating_diff}");
        for (idx, (&g, &rf)) in gpu_guesses.iter().zip(&ref_guesses).enumerate() {
            if rf.abs() >= 0.25 {
                assert_eq!(
                    g > 0.0,
                    rf > 0.0,
                    "case {case_idx} side={side} idx={idx} sign mismatch: gpu={g} ref={rf}"
                );
            }
        }
        assert!(mae < 0.09, "case {case_idx} side={side} mae={mae:.6} >= 0.09");
    }
    assert_eq!(off, data.len());
}

#[test]
fn look_reuses_reading_in_same_square_and_newer_request_replaces_waiting_one() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let make_req = |id: u64, x: f32, y: f32| layer_render::LookRequest {
        id,
        stroke: 1,
        source: source.clone(),
        region: [40, 20, 280, 280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x, y, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };

    let req1 = make_req(1, 170.0, 140.0);
    r.prepare_look(Some(&req1));
    let mut saw_reading_1 = false;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    let look1 = loop {
        assert!(std::time::Instant::now() < deadline, "look 1 timed out");
        r.step_object_prefetch().unwrap();
        if matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(j)) if matches!(j.state, super::reading::LookState::Reading(_))) {
            saw_reading_1 = true;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() { break look; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(saw_reading_1);
    assert_eq!(look1.id, 1);
    assert!(look1.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 1);

    let req2 = make_req(2, 185.0, 145.0);
    let req3 = make_req(3, 195.0, 150.0);
    let req4 = make_req(4, 205.0, 155.0);
    r.prepare_look(Some(&req2));
    r.step_object_prefetch().unwrap();
    assert!(
        matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(j)) if j.request.id == 2 && !matches!(j.state, super::reading::LookState::Reading(_))),
        "same-square look 2 must skip Reading and run Answer directly"
    );

    r.prepare_look(Some(&req3));
    r.prepare_look(Some(&req4));
    assert_eq!(r.network_work.look_wish.as_ref().map(|w| w.id), Some(4));
    assert!(matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(j)) if j.request.id == 2));

    let mut received = Vec::new();
    let mut saw_reading_again = false;
    while received.len() < 2 {
        assert!(std::time::Instant::now() < deadline, "queued looks timed out");
        r.step_object_prefetch().unwrap();
        if matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(j)) if matches!(j.state, super::reading::LookState::Reading(_))) {
            saw_reading_again = true;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            assert!(look.guesses.is_some());
            received.push(look.id);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!saw_reading_again, "same-square looks must reuse the cached reading");
    assert_eq!(received, vec![2, 4], "running look 2 must finish and waiting look 4 must replace look 3");
    assert!(r.take_look().is_none());
}

#[test]
fn late_completion_reports_do_not_shrink_the_pieces_and_a_fast_gpu_gets_larger_ones() {
    use super::steps::{PASS_NOMINAL_MS, SUBMISSION_MS, paced};
    let after = |busy_ms: fn(f64) -> f64| (0..200).fold(1., |slowness, _| {
        let nominal_ms = (SUBMISSION_MS / slowness).max(PASS_NOMINAL_MS);
        paced(slowness, nominal_ms, busy_ms(nominal_ms))
    });
    assert_eq!(after(|nominal_ms| nominal_ms * 0.5 + 6.), 1.);
    assert!(after(|nominal_ms| nominal_ms * 0.05) < 0.06);
}

#[test]
fn look_runs_during_selection_paint_in_small_steps_without_waiting() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };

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
        area: None,
        finish: false,
        restart: false,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while !r.paint_selection(&contact).unwrap() {
        assert!(std::time::Instant::now() < deadline, "selection_paint compile timed out");
        r.compilation.drive();
    }
    let outline_wish = layer_render::OutlineMapWish { source: source.clone(), region: [0, 0, extent[0], extent[1]], paused: false };
    r.prepare_outline_map(Some(&outline_wish));
    let req = layer_render::LookRequest {
        id: 7,
        stroke: 7,
        source,
        region: [40, 20, 280, 280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&req));
    assert_eq!(r.outline_map_outstanding(), None, "outline map pauses during selection paint");
    assert!(r.look_outstanding().is_some(), "look runs while selection paint contact is held");

    let mut frames_with_reading_progress = 0usize;
    let mut last_passes = 0usize;
    let look = loop {
        assert!(std::time::Instant::now() < deadline, "look during selection paint timed out");
        submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
        if let Some(super::reading::ActiveJob::Look(j)) = &r.network_work.active
            && let super::reading::LookState::Reading(rjob) = &j.state
            && rjob.completed_passes > last_passes
        {
            frames_with_reading_progress += 1;
            last_passes = rjob.completed_passes;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(look.id, 7);
    assert!(look.guesses.is_some());
    assert!(frames_with_reading_progress >= 2, "look must advance incrementally across frames, not block in one frame");
    assert!(r.selection_painter.as_ref().is_some_and(|p| p.active.is_some()));
    r.cancel_selection_paint();
}

#[test]
fn look_handles_refused_memory_changed_picture_and_device_loss_cleanly() {
    use layer_render::CanvasRenderer;
    let (mut doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let budget = r.factory.memory_budget().clone();
    let headroom = budget.import_headroom_bytes();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let req_refused = layer_render::LookRequest {
        id: 10,
        stroke: 10,
        source: layer_render::RegionSource::Composite,
        region: [40, 20, 280, 280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let required = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req_refused, true, capture_page);
    assert!(headroom > required);
    let pressure = budget.admit_import(headroom - (required - 4096)).unwrap();
    r.prepare_look(Some(&req_refused));
    r.step_object_prefetch().unwrap();
    let refused = r.take_look().expect("memory refusal must return a look without guesses");
    assert_eq!(refused.id, 10);
    assert!(refused.guesses.is_none());
    assert!(refused.previous.is_none());
    assert_eq!(r.look_storage_bytes(), 0);
    drop(pressure);
    assert_eq!(budget.snapshot().reserved_bytes, 0);

    let req_live = layer_render::LookRequest { id: 11, ..req_refused.clone() };
    let look_live = drive_look(&mut r, &req_live);
    assert!(look_live.guesses.is_some());
    assert!(r.look_storage_bytes() > 0);
    assert_eq!(budget.snapshot().reserved_bytes, r.look_storage_bytes());
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [10, 20, 30, 255]));
    crate::test_support::submit_settled(&mut r, packet(doc.scene(), extent));
    assert_eq!(r.look_storage_bytes(), 0, "changed picture must clear cached look reading");
    assert_eq!(budget.snapshot().reserved_bytes, 0);

    let snap_a = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let req_a = layer_render::LookRequest { id: 12, source: snap_a, ..req_refused.clone() };
    let _ = drive_look(&mut r, &req_a);
    assert!(r.look_storage_bytes() > 0);
    r.prepare_look(None);
    let _ = r.device.wait_queue();
    assert_eq!(r.look_storage_bytes(), 0);
    assert_eq!(budget.snapshot().reserved_bytes, 0);

    let snap_b = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let req_run = layer_render::LookRequest { id: 13, source: snap_b.clone(), ..req_refused.clone() };
    let req_wait = layer_render::LookRequest { id: 14, source: snap_b, ..req_refused };
    r.prepare_look(Some(&req_run));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while r.look_storage_bytes() == 0 {
        assert!(std::time::Instant::now() < deadline, "look never allocated before device loss");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    r.prepare_look(Some(&req_wait));
    r.factory.on_device_lost()("Canvas GPU stopped (Unknown): look test".into());
    let _ = r.poll_pending(packet(doc.scene(), extent).view);
    assert_eq!(r.look_storage_bytes(), 0);
    assert_eq!(r.look_outstanding(), None);
    assert!(r.take_look().is_none());
    assert!(r.network_work.look_wish.is_none());
    r.prepare_look(Some(&req_wait));
    assert!(r.network_work.look_wish.is_none());
    assert_eq!(r.look_storage_bytes(), 0);
}

#[test]
fn look_keeps_three_reserved_readings_ignores_answered_id_and_evicts_oldest_under_pressure() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let budget = r.factory.memory_budget().clone();
    let make_req = |id: u64, region: [u32; 4], side: u32| layer_render::LookRequest {
        id,
        stroke: 1,
        source: source.clone(),
        region,
        side,
        points: Arc::from([layer_render::SnapPoint { x: (region[0] + region[2] / 2) as f32, y: (region[1] + region[3] / 2) as f32, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let run_counting_reads = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> (layer_render::Look, bool) {
        r.prepare_look(Some(req));
        let mut read = false;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            if matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(j)) if matches!(j.state, super::reading::LookState::Reading(_))) {
                read = true;
            }
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                crate::test_support::complete(r);
                return (look, read);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };

    let sq_a = [20, 20, 180, 180];
    let sq_b = [120, 40, 180, 180];
    let extra_sqs: [[u32; 4]; 6] = [
        [220, 60, 180, 180],
        [40, 60, 180, 180],
        [140, 80, 180, 180],
        [200, 100, 180, 180],
        [100, 120, 180, 180],
        [160, 140, 180, 180],
    ];
    let sq_d = [60, 100, 180, 180];
    let sq_e = [80, 80, 180, 180];

    let (la1, r1) = run_counting_reads(&mut r, &make_req(1, sq_a, 256));
    assert!(r1 && la1.guesses.is_some());
    let one_kept = r.look_storage_bytes();
    assert!(one_kept > 0);
    assert_eq!(budget.snapshot().reserved_bytes, one_kept);

    let (lb, r2) = run_counting_reads(&mut r, &make_req(2, sq_b, 256));
    assert!(r2 && lb.guesses.is_some());
    for (idx, sq) in extra_sqs.iter().enumerate() {
        let (lx, rx) = run_counting_reads(&mut r, &make_req(3 + idx as u64, *sq, 256));
        assert!(rx && lx.guesses.is_some());
    }
    assert_eq!(r.network_work.look_readings.len(), 8);
    assert_eq!(budget.snapshot().reserved_bytes, one_kept * 8);

    let req_a4 = make_req(10, sq_a, 256);
    let (la4, r4) = run_counting_reads(&mut r, &req_a4);
    assert!(!r4 && la4.guesses.is_some(), "square A must still be cached across eight squares");

    r.prepare_look(Some(&req_a4));
    assert_eq!(r.look_outstanding(), None, "asking again with an already-answered id must do nothing");
    r.step_object_prefetch().unwrap();
    assert!(r.take_look().is_none());

    let (la5, r5) = run_counting_reads(&mut r, &make_req(11, sq_a, 256));
    assert!(!r5 && la5.guesses.is_some(), "new id on square A after its answer must reuse kept reading");
    assert_eq!(r.network_work.look_readings.len(), 8);

    let (ld, r6) = run_counting_reads(&mut r, &make_req(12, sq_d, 256));
    assert!(r6 && ld.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 8);
    let (_, r7) = run_counting_reads(&mut r, &make_req(13, sq_a, 256));
    assert!(!r7, "eviction must drop oldest square B, not recently used square A");
    assert!(r.network_work.look_readings.iter().all(|k| k.reading.region != sq_b));

    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let req_e = make_req(14, sq_e, 256);
    let peak_e = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req_e, true, capture_page);
    let headroom = budget.import_headroom_bytes();
    assert!(headroom > peak_e);
    let hold_some = budget.admit_import(headroom - (peak_e - one_kept / 2)).unwrap();
    let (le, re) = run_counting_reads(&mut r, &req_e);
    assert!(re && le.guesses.is_some(), "evicting oldest kept reading must let new look succeed");
    assert_eq!(r.network_work.look_readings.len(), 8);
    assert_eq!(r.network_work.look_readings[6].reading.region, sq_a);
    assert_eq!(r.network_work.look_readings[7].reading.region, sq_e);
    drop(hold_some);

    let req_f = make_req(15, sq_b, 384);
    let peak_f = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req_f, true, capture_page);
    let headroom2 = budget.import_headroom_bytes();
    assert!(peak_f > one_kept * 8 + 4096);
    let hold_all = budget.admit_import(headroom2 - (peak_f - one_kept * 8 - 4096)).unwrap();
    let (lf, _) = run_counting_reads(&mut r, &req_f);
    assert!(lf.guesses.is_none(), "when room still lacks after evicting all kept readings, look returns refused");
    assert!(r.network_work.look_readings.is_empty(), "refusal must have evicted every kept reading first");
    assert_eq!(r.look_storage_bytes(), 0);
    drop(hold_all);
    assert_eq!(budget.snapshot().reserved_bytes, 0);
}

#[test]
fn look_answers_same_id_after_evaluation_changes_mid_look() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let req = layer_render::LookRequest {
        id: 77,
        stroke: 77,
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [60, 30, 200, 200],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&req));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        assert!(std::time::Instant::now() < deadline, "look never began reading");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(job)) if matches!(&job.state, super::reading::LookState::Reading(rj) if rj.completed_passes > 0)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    r.submit(FramePacket { blend_space: layer_core::BlendSpace::Perceptual, ..packet(doc.scene(), extent) }).unwrap();
    loop {
        assert!(std::time::Instant::now() < deadline, "look {} timed out after evaluation change", req.id);
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            assert_eq!(look.id, req.id);
            assert!(look.guesses.is_some(), "same id must still get an answer after evaluation change");
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn look_768_preserves_smaller_kept_readings_under_memory_pressure_and_reuses_warmed_shaders() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let make_req = |id: u64, region: [u32; 4], side: u32| layer_render::LookRequest {
        id,
        stroke: 1,
        source: source.clone(),
        region,
        side,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };

    let page = [0, 0, extent[0], extent[1]];
    let last_crop = [20, 10, extent[0] - 40, extent[1] - 20];
    let l1 = drive_look(&mut r, &make_req(1, [40, 20, 240, 240], 256));
    assert!(l1.guesses.is_some());
    let l2 = drive_look(&mut r, &make_req(2, page, 640));
    assert!(l2.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 2);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let edge = super::edge_pipelines(&r.device);
    while !edge.iter().all(crate::deferred::Deferred::ready) {
        assert!(std::time::Instant::now() < deadline, "warmed snap shaders never finished");
        r.compilation.drive();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let req_768 = make_req(3, last_crop, 768);
    let eb = pipelines(&r.device).elem_bytes();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: crate::PAGE_SIZE, height: crate::PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let peak_768 = super::reading::look_peak_bytes(eb, &req_768, true, capture_page);
    let budget = r.factory.memory_budget().clone();
    let headroom = budget.import_headroom_bytes();
    let drain = budget.admit_import(headroom - (peak_768 - 4096)).unwrap();
    let refused = drive_look(&mut r, &req_768);
    assert!(refused.guesses.is_none(), "768 look over budget must refuse cleanly");
    assert_eq!(r.network_work.look_readings.len(), 2, "768 refusal must keep the two finding readings");
    assert!(r.network_work.look_readings.iter().all(|k| k.reading.side <= 384 || k.reading.region == page));
    assert!(r.snap_selection_available(extent), "640 tool remains available");
    drop(drain);

    let req_768_ok = make_req(4, last_crop, 768);
    r.prepare_look(Some(&req_768_ok));
    r.step_object_prefetch().unwrap();
    assert_eq!(r.snap_loading_progress(), None, "768 shaders must already be ready after first look");
    let l4 = loop {
        assert!(std::time::Instant::now() < deadline, "768 look timed out");
        r.step_object_prefetch().unwrap();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() { break look; }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(l4.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 3);

    for (idx, xy) in [(10, 10), (30, 10), (50, 10), (70, 10), (90, 10), (110, 10)].into_iter().enumerate() {
        let lx = drive_look(&mut r, &make_req(5 + idx as u64, [xy.0, xy.1, 200, 200], 256));
        assert!(lx.guesses.is_some());
    }
    assert_eq!(r.network_work.look_readings.len(), 8);
    assert!(
        r.network_work.look_readings.iter().all(|k| k.reading.side <= 384 || k.reading.region == page),
        "kept 768 reading must be evicted first rather than pushing out finding or page readings"
    );
}

#[test]
fn animated_scene_pins_one_evaluation_through_looks_and_edge_settle_while_rejecting_real_edits() {
    use layer_render::CanvasRenderer;
    let (mut doc, extent) = make_look_scene_doc();
    let mut grain = layer_core::EffectInstance::new(
        layer_core::bundled_effect_catalog().get("film_grain").unwrap().program(),
    );
    grain.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
    grain.set("amount", layer_core::EffectValue::Number(45.0)).unwrap();
    let grain_id = doc.artwork.effects.insert(
        layer_core::authored::PortableId::random(),
        layer_core::authored::EffectApplication::new(grain.program, grain.values, extent),
    ).unwrap();
    let grain_occ = doc.artwork.occurrences.insert(
        layer_core::authored::PortableId::random(),
        layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Effect(grain_id), "Grain"),
    ).unwrap();
    let stack = doc.composition().result;
    doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, grain_occ);
    let edit = layer_core::Edit::Stack(layer_core::authored::RecordChange {
        handle: stack,
        id: doc.artwork.stacks.id(stack).unwrap(),
        value: doc.artwork.stacks.get(stack).cloned(),
    });
    doc.apply(edit).unwrap();
    assert!(crate::animates(doc.scene()), "test scene must animate");

    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    let mut t = 1.0f32;
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, time_seconds: t, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let req1 = layer_render::LookRequest {
        id: 101,
        stroke: 501,
        source: source.clone(),
        region: [40, 20, 240, 200],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&req1));
    r.step_object_prefetch().unwrap();
    let mut look1 = None;
    for _ in 0..200 {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            look1 = Some(look);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let look1 = look1.expect("look 1 must finish even when animation time advances on every step");
    assert_eq!(look1.id, 101);
    assert!(look1.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 1);
    let kept_rev = r.network_work.look_readings[0].reading.revision;

    let req2 = layer_render::LookRequest {
        id: 102,
        points: Arc::from([layer_render::SnapPoint { x: 165.0, y: 135.0, adding: true }]),
        ..req1.clone()
    };
    r.prepare_look(Some(&req2));
    let mut look2 = None;
    for _ in 0..200 {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            look2 = Some(look);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let look2 = look2.expect("look 2 must finish while animation advances");
    assert_eq!(look2.id, 102);
    assert!(look2.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 1);
    assert_eq!(r.network_work.look_readings[0].reading.revision, kept_rev, "second look must reuse pinned reading");

    let [vw, vh] = look1.valid;
    let cells = Arc::from(look1.guess(0).unwrap().to_vec());
    let marks = Arc::from(vec![0u8; (vw * vh) as usize]);
    let paint_req = |src: layer_render::RegionSource| layer_render::SelectionPaint {
        id: 501,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.0,
        gradient: None,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        dabs: Vec::new(),
        enclosed: None,
        area: Some(Arc::new(layer_render::PaintArea {
            region: req1.region,
            side: req1.side,
            cells: Arc::clone(&cells),
            settle: Some(layer_render::PaintSettle { source: src, marks: Arc::clone(&marks), antialias: true }),
        })),
        finish: true,
        restart: false,
    };
    let req_settle = paint_req(source.clone());
    let mut submitted = false;
    let mut settled_animated = None;
    for _ in 0..400 {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if !submitted && r.paint_selection(&req_settle).unwrap() {
            submitted = true;
        }
        if submitted && let Some(res) = r.take_selection_paint() {
            let animated_pixels = res.unwrap().pixels;

            let mut frozen = WgpuRasterizer::new_native_headless(DocumentColor {
                space: RgbSpace::Srgb,
                depth: SampleDepth::F32,
            })
            .unwrap();
            crate::test_support::submit_settled(&mut frozen, FramePacket { reset_layers: true, time_seconds: 1.0, ..packet(doc.scene(), extent) });
            let frozen_req = paint_req(layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All });
            while !frozen.paint_selection(&frozen_req).unwrap() {
                frozen.compilation.drive();
                let _ = frozen.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let frozen_pixels = loop {
                let _ = frozen.device.poll(wgpu::PollType::Poll);
                if let Some(res) = frozen.take_selection_paint() { break res.unwrap().pixels; }
                std::thread::sleep(std::time::Duration::from_millis(1));
            };
            assert_eq!(animated_pixels.words(), frozen_pixels.words(), "edge settle must use the stroke's pinned t=1.0 evaluation");
            settled_animated = Some(animated_pixels);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(settled_animated.is_some(), "edge settle readback must complete while animation advances");

    let comp_req = layer_render::LookRequest {
        id: 103,
        stroke: 502,
        source: layer_render::RegionSource::Composite,
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&comp_req));
    let mut started_reading = false;
    for _ in 0..200 {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(job)) if matches!(&job.state, super::reading::LookState::Reading(rj) if rj.completed_passes > 0)) {
            started_reading = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(started_reading, "composite look should start reading");
    let amount_idx = doc.artwork.effects.get(grain_id).unwrap().program.parameters.iter().position(|p| p.key.as_ref() == "amount").unwrap();
    doc.artwork.effects.get_mut(grain_id).unwrap().values[amount_idx] = layer_core::EffectValue::Number(0.0);
    doc.revision += 1;
    t += 0.016;
    r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.network_work.look_readings.is_empty(), "real edit of source must invalidate kept readings");
    let mut look3 = None;
    for _ in 0..200 {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            look3 = Some(look);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let look3 = look3.expect("composite look must finish after real edit restarts it");
    assert_eq!(look3.id, 103);
    assert!(look3.guesses.is_some());
}

fn animated_grain_scene_doc() -> (layer_core::Document, [u32; 2]) {
    let (mut doc, extent) = make_look_scene_doc();
    let mut grain = layer_core::EffectInstance::new(
        layer_core::bundled_effect_catalog().get("film_grain").unwrap().program(),
    );
    grain.set("animate", layer_core::EffectValue::Toggle(true)).unwrap();
    grain.set("amount", layer_core::EffectValue::Number(45.0)).unwrap();
    let grain_id = doc.artwork.effects.insert(
        layer_core::authored::PortableId::random(),
        layer_core::authored::EffectApplication::new(grain.program, grain.values, extent),
    ).unwrap();
    let grain_occ = doc.artwork.occurrences.insert(
        layer_core::authored::PortableId::random(),
        layer_core::authored::Occurrence::new(layer_core::authored::OccurrenceContent::Effect(grain_id), "Grain"),
    ).unwrap();
    let stack = doc.composition().result;
    doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, grain_occ);
    let edit = layer_core::Edit::Stack(layer_core::authored::RecordChange {
        handle: stack,
        id: doc.artwork.stacks.id(stack).unwrap(),
        value: doc.artwork.stacks.get(stack).cloned(),
    });
    doc.apply(edit).unwrap();
    assert!(crate::animates(doc.scene()));
    (doc, extent)
}

fn run_animated_look(
    r: &mut WgpuRasterizer,
    doc: &layer_core::Document,
    extent: [u32; 2],
    req: &layer_render::LookRequest,
    t: &mut f32,
) -> layer_render::Look {
    use layer_render::CanvasRenderer;
    r.prepare_look(Some(req));
    for _ in 0..200 {
        *t += 0.016;
        r.submit(FramePacket { time_seconds: *t, ..packet(doc.scene(), extent) }).unwrap();
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            return look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("animated look {} did not finish", req.id);
}

fn settle_animated_selection(
    r: &mut WgpuRasterizer,
    doc: &layer_core::Document,
    extent: [u32; 2],
    req: &layer_render::SelectionPaint,
    t: &mut f32,
) -> Arc<layer_core::SelectionPixels> {
    use layer_render::CanvasRenderer;
    let mut submitted = false;
    for _ in 0..400 {
        *t += 0.016;
        r.submit(FramePacket { time_seconds: *t, ..packet(doc.scene(), extent) }).unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if !submitted && r.paint_selection(req).unwrap() {
            submitted = true;
        }
        if submitted && let Some(res) = r.take_selection_paint() {
            return res.unwrap().pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    panic!("animated edge settle {} did not complete readback", req.id);
}

fn settle_frozen_selection(
    doc: &layer_core::Document,
    extent: [u32; 2],
    req: &layer_render::SelectionPaint,
    frozen_time: f32,
) -> Arc<layer_core::SelectionPixels> {
    use layer_render::CanvasRenderer;
    let mut frozen = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    crate::test_support::submit_settled(
        &mut frozen,
        FramePacket { reset_layers: true, time_seconds: frozen_time, ..packet(doc.scene(), extent) },
    );
    while !frozen.paint_selection(req).unwrap() {
        frozen.compilation.drive();
        let _ = frozen.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    loop {
        let _ = frozen.device.poll(wgpu::PollType::Poll);
        if let Some(res) = frozen.take_selection_paint() {
            return res.unwrap().pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[test]
fn animated_second_stroke_in_same_square_and_fresh_square_after_clock_moves_uses_fresh_time() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = animated_grain_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    let mut t = 1.0f32;
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, time_seconds: t, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let same_region = [40, 20, 240, 200];
    let make_paint = |id: u64, region: [u32; 4], look: &layer_render::Look| {
        let [vw, vh] = look.valid;
        let cells = Arc::from(look.guess(0).unwrap().to_vec());
        let marks = Arc::from(vec![0u8; (vw * vh) as usize]);
        layer_render::SelectionPaint {
            id,
            before: Arc::new(layer_core::Selection::empty()),
            mode: layer_render::SelectionPaintMode::Add,
            opacity: 1.0,
            gray: 0.0,
            gradient: None,
            style: crate::tests::test_style(layer_core::BrushExecution::Dry),
            dabs: Vec::new(),
            enclosed: None,
            area: Some(Arc::new(layer_render::PaintArea {
                region,
                side: 256,
                cells,
                settle: Some(layer_render::PaintSettle { source: source.clone(), marks, antialias: true }),
            })),
            finish: true,
            restart: false,
        }
    };

    let req_a = layer_render::LookRequest {
        id: 201,
        stroke: 501,
        source: source.clone(),
        region: same_region,
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let look_a = run_animated_look(&mut r, &doc, extent, &req_a, &mut t);
    let rev_a = r.network_work.look_readings[0].reading.revision;
    let time_a = r.network_work.look_readings[0].reading.frame_eval.as_ref().unwrap().time;
    assert!((time_a - 1.016).abs() < 0.05, "stroke A must pin near t=1.0, got {time_a}");
    let paint_a = make_paint(501, same_region, &look_a);
    let pixels_a = settle_animated_selection(&mut r, &doc, extent, &paint_a, &mut t);
    assert_eq!(pixels_a.words(), settle_frozen_selection(&doc, extent, &paint_a, time_a).words());
    assert!(r.network_work.look_pinned_eval.is_none(), "completed stroke must release its pinned animated evaluation");
    assert!(r.network_work.look_readings.is_empty(), "completed stroke must expire its animated kept reading");

    t = 5.0;
    r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
    let req_b = layer_render::LookRequest { id: 202, stroke: 502, ..req_a.clone() };
    let look_b = run_animated_look(&mut r, &doc, extent, &req_b, &mut t);
    let kept_b = r.network_work.look_readings.last().expect("stroke B reading");
    let time_b = kept_b.reading.frame_eval.as_ref().unwrap().time;
    assert!(time_b >= 5.0, "second stroke in same square must not reuse stroke A's t={time_a} reading, got {time_b}");
    assert_ne!(kept_b.reading.revision, rev_a, "second stroke in same square must re-read animated scene");
    let paint_b = make_paint(502, same_region, &look_b);
    let pixels_b = settle_animated_selection(&mut r, &doc, extent, &paint_b, &mut t);
    assert_eq!(pixels_b.words(), settle_frozen_selection(&doc, extent, &paint_b, time_b).words());

    t = 9.0;
    r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
    let fresh_region = [20, 10, 220, 190];
    let req_c = layer_render::LookRequest { id: 203, stroke: 503, region: fresh_region, ..req_a };
    let look_c = run_animated_look(&mut r, &doc, extent, &req_c, &mut t);
    let time_c = r.network_work.look_readings.last().unwrap().reading.frame_eval.as_ref().unwrap().time;
    assert!(time_c >= 9.0, "fresh square on later stroke must evaluate at t>=9.0, got {time_c}");
    let paint_c = make_paint(503, fresh_region, &look_c);
    let pixels_c = settle_animated_selection(&mut r, &doc, extent, &paint_c, &mut t);
    assert_eq!(pixels_c.words(), settle_frozen_selection(&doc, extent, &paint_c, time_c).words());
}

#[test]
fn animated_stroke_queued_before_first_settles_gets_fresh_time_while_first_keeps_its_pin() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = animated_grain_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    let mut t = 1.0f32;
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, time_seconds: t, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let region = [40, 20, 240, 200];

    let req_a = layer_render::LookRequest {
        id: 301,
        stroke: 601,
        source: source.clone(),
        region,
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let look_a = run_animated_look(&mut r, &doc, extent, &req_a, &mut t);
    let time_a = r.network_work.look_readings[0].reading.frame_eval.as_ref().unwrap().time;
    let [vw, vh] = look_a.valid;
    let paint_a = layer_render::SelectionPaint {
        id: 601,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.0,
        gradient: None,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        dabs: Vec::new(),
        enclosed: None,
        area: Some(Arc::new(layer_render::PaintArea {
            region,
            side: 256,
            cells: Arc::from(look_a.guess(0).unwrap().to_vec()),
            settle: Some(layer_render::PaintSettle {
                source: source.clone(),
                marks: Arc::from(vec![0u8; (vw * vh) as usize]),
                antialias: true,
            }),
        })),
        finish: true,
        restart: false,
    };

    let mut submitted_a = r.paint_selection(&paint_a).unwrap();
    t = 7.0;
    r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
    let pixels_a = loop {
        t += 0.016;
        r.submit(FramePacket { time_seconds: t, ..packet(doc.scene(), extent) }).unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if !submitted_a && r.paint_selection(&paint_a).unwrap() {
            submitted_a = true;
        }
        if submitted_a && let Some(res) = r.take_selection_paint() {
            break res.unwrap().pixels;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(
        pixels_a.words(),
        settle_frozen_selection(&doc, extent, &paint_a, time_a).words(),
        "stroke A must finish settling with its own pinned evaluation even after clock jumps to 7.0"
    );

    let req_b = layer_render::LookRequest { id: 302, stroke: 602, ..req_a };
    let look_b = run_animated_look(&mut r, &doc, extent, &req_b, &mut t);
    let time_b = r.network_work.look_readings.last().unwrap().reading.frame_eval.as_ref().unwrap().time;
    assert!(time_b >= 7.0, "queued stroke B starting after A settles must evaluate at t>=7.0, got {time_b}");
    let [vw_b, vh_b] = look_b.valid;
    let paint_b = layer_render::SelectionPaint {
        id: 602,
        area: Some(Arc::new(layer_render::PaintArea {
            region,
            side: 256,
            cells: Arc::from(look_b.guess(0).unwrap().to_vec()),
            settle: Some(layer_render::PaintSettle {
                source,
                marks: Arc::from(vec![0u8; (vw_b * vh_b) as usize]),
                antialias: true,
            }),
        })),
        ..paint_a
    };
    let pixels_b = settle_animated_selection(&mut r, &doc, extent, &paint_b, &mut t);
    assert_eq!(pixels_b.words(), settle_frozen_selection(&doc, extent, &paint_b, time_b).words());
}

#[test]
fn active_look_during_selection_paint_never_reports_selection_paint_blocked_on_gpu() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    r.set_preparation_wake(Arc::new(|| {}));
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let mut dab = crate::layer_tests::dab([1.; 4]);
    dab.center = layer_core::Point { x: 170.0, y: 140.0 };
    dab.radii = [8.0; 2];
    let contact = layer_render::SelectionPaint {
        id: 7,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.5,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        gradient: None,
        dabs: vec![dab],
        enclosed: None,
        area: None,
        finish: false,
        restart: false,
    };
    while !r.paint_selection(&contact).unwrap() {
        r.compilation.drive();
    }
    let _held = r.compilation.batch();
    let req = layer_render::LookRequest {
        id: 7,
        stroke: 7,
        source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        region: [40, 20, 280, 280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 140.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&req));
    r.step_object_prefetch().unwrap();
    assert!(matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(_))));
    assert!(!r.look_retiring());
    assert_eq!(r.selection_paint_outstanding(), None);
    let _ = r.outlook(r.stamp());
}

#[test]
fn half_page_4x_square_matches_cpu_half_size_average_within_one_level() {
    use layer_render::CanvasRenderer;
    let extent = [1027u32, 1025u32];
    let pixel_at = |x: u32, y: u32| -> [u8; 4] {
        if x == 0 {
            [0, 0, 0, 255]
        } else if x == extent[0] - 1 || y == extent[1] - 1 {
            [250, 20, 230, 255]
        } else if x < 512 && y < 512 {
            [240, ((x * 255) / 512) as u8, ((y * 255) / 512) as u8, 255]
        } else {
            [((x * 3 + y * 5) % 256) as u8, ((x * 7 + 40) % 256) as u8, ((y * 11 + 80) % 256) as u8, 255]
        }
    };
    let mut doc = paint_document(extent, "half-page-accuracy");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, pixel_at));
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };

    let [half_w, half_h] = [extent[0].div_ceil(2), extent[1].div_ceil(2)];
    let mut cpu_half = vec![[0u8; 3]; (half_w * half_h) as usize];
    for hy in 0..half_h {
        let y0 = hy * 2;
        let y1 = (y0 + 1).min(extent[1] - 1);
        for hx in 0..half_w {
            let x0 = hx * 2;
            let x1 = (x0 + 1).min(extent[0] - 1);
            let samples = [pixel_at(x0, y0), pixel_at(x1, y0), pixel_at(x0, y1), pixel_at(x1, y1)];
            let mut avg = [0u8; 3];
            for c in 0..3 {
                let s: u32 = samples.iter().map(|p| u32::from(p[c])).sum();
                avg[c] = ((s as f32 * 0.25).round().clamp(0.0, 255.0)) as u8;
            }
            cpu_half[(hy * half_w + hx) as usize] = avg;
        }
    }

    for (idx, region) in [[1, 1, 1024, 1024], [3, 1, 1024, 1024], [0, 0, 1027, 1025]].into_iter().enumerate() {
        let side = 256u32;
        let req = layer_render::LookRequest {
            id: 400 + idx as u64,
            stroke: 400,
            source: source.clone(),
            region,
            side,
            points: Arc::from([layer_render::SnapPoint { x: 500.0, y: 500.0, adding: true }]),
            marks: Arc::from([]),
            previous: None,
        };
        r.prepare_look(Some(&req));
        r.try_start_look();
        let Some(super::reading::ActiveJob::Look(mut job)) = r.network_work.active.take() else {
            panic!("case {idx}: look job did not start");
        };
        let super::reading::LookState::Reading(mut rjob) = job.state else {
            panic!("case {idx}: expected Reading state");
        };
        let cut = rjob
            .run
            .steps
            .iter()
            .position(|s| matches!(s, super::steps::Step::Work(w) if matches!(w.kind, super::steps::WorkKind::FinalizeImage { .. })))
            .expect("FinalizeImage step");
        rjob.run.steps.truncate(cut);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        loop {
            let (next, outcome) = r.step_reading_job(rjob, crate::compile::Class::Visible, "half page accuracy test");
            rjob = next;
            match outcome.unwrap() {
                Some(_) => {
                    let _ = r.device.wait_queue();
                    break;
                }
                None => {
                    assert!(std::time::Instant::now() < deadline, "case {idx}: timed out");
                    r.compilation.drive();
                    let _ = r.device.poll(wgpu::PollType::Poll);
                }
            }
        }
        let [ww, hh] = rjob.valid;
        let raw = pollster::block_on(read_buffer_async(&r.device, &r.queue, rjob.scratch[0].as_ref().unwrap())).unwrap();
        let vals: Vec<f32> = raw.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
        let [rx, ry, rw, rh] = region;
        let (scale_x, scale_y) = (rw as f32 / ww as f32, rh as f32 / hh as f32);
        let mut max_diff = 0.0f32;
        for dy in 0..hh {
            let sy0 = (ry as f32 + dy as f32 * scale_y) * 0.5;
            let sy1 = (ry as f32 + (dy + 1) as f32 * scale_y) * 0.5;
            let (iy_lo, iy_hi) = (sy0.floor() as u32, (sy1.ceil() as u32).min(half_h));
            for dx in 0..ww {
                let sx0 = (rx as f32 + dx as f32 * scale_x) * 0.5;
                let sx1 = (rx as f32 + (dx + 1) as f32 * scale_x) * 0.5;
                let (ix_lo, ix_hi) = (sx0.floor() as u32, (sx1.ceil() as u32).min(half_w));
                let mut sum = [0.0f32; 3];
                let mut sum_w = 0.0f32;
                for iy in iy_lo..iy_hi {
                    let wy = ((iy + 1) as f32).min(sy1) - (iy as f32).max(sy0);
                    for ix in ix_lo..ix_hi {
                        let wx = ((ix + 1) as f32).min(sx1) - (ix as f32).max(sx0);
                        let wt = (wx * wy).max(0.0);
                        if wt > 0.0 {
                            let c = cpu_half[(iy * half_w + ix) as usize];
                            for k in 0..3 {
                                sum[k] += f32::from(c[k]) * wt;
                            }
                            sum_w += wt;
                        }
                    }
                }
                let base = ((dy * side + dx) * 4) as usize;
                let gpu_w = vals[base + 3];
                assert!(gpu_w > 0.0 && sum_w > 0.0);
                for k in 0..3 {
                    let diff = (vals[base + k] / gpu_w - sum[k] / sum_w).abs();
                    max_diff = max_diff.max(diff);
                }
            }
        }
        assert!(
            max_diff <= 1.0,
            "case {idx} region={region:?}: GPU half-size average differed from CPU half-size average by {max_diff} levels"
        );
        job.state = super::reading::LookState::Reading(rjob);
        drop(job);
    }
}

#[test]
fn the_rough_edge_reads_the_half_size_copy() {
    use layer_render::CanvasRenderer;
    let extent = [2048u32, 2048];
    let mut doc = paint_document(extent, "half-page-edge");
    let from_middle = |x: f32, y: f32| (x - 1024.0).hypot(y - 1024.0);
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            let shade = ((x * 7 + y * 13) % 23) as u8;
            if from_middle(x as f32, y as f32) <= 700.0 { [220 - shade, 80, 50 + shade, 255] } else { [30 + shade, 55, 95, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    pollster::block_on(r.compilation.prepare_all(pipelines(&r.device).snap(&r.device).all().iter())).unwrap();
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let cells = (0..96 * 96).map(|at| {
        let [x, y] = [at % 96, at / 96].map(|cell| (cell as f32 + 0.5) * 2048.0 / 96.0);
        ((710.0 - from_middle(x, y)) * 0.25).clamp(-6.0, 6.0)
    });
    let area = layer_render::PaintArea { region: [0, 0, 2048, 2048], side: 384, cells: cells.clone().collect(), settle: None };
    let settle = layer_render::PaintSettle { source: source.clone(), marks: cells.map(|cell| u8::from(cell >= 6.0)).collect(), antialias: true };
    let outline = |r: &mut WgpuRasterizer| {
        let before = crate::test_support::PassCounts::snapshot();
        let mut job = super::snap::AreaSettle::new(r, 1, &area, &settle).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let settled = loop {
            assert!(std::time::Instant::now() < deadline, "edge settle timed out");
            crate::test_support::settle_decodes(r);
            if let Some((settled, _)) = job.step(r).unwrap() { break settled; }
            crate::test_support::complete(r);
        };
        let captured = crate::test_support::PassCounts::snapshot().delta(before).capture_regions;
        (super::snap_tests::readback_u32_range(r, &settled, 8, 512 * 2048), captured)
    };
    let (from_page, page_captures) = outline(&mut r);
    drive_look(&mut r, &layer_render::LookRequest {
        id: 1,
        stroke: 1,
        source,
        region: area.region,
        side: area.side,
        points: Arc::from([layer_render::SnapPoint { x: 1024.0, y: 1024.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    });
    let (from_copy, copy_captures) = outline(&mut r);
    assert_eq!(from_copy, from_page);
    assert!(copy_captures * 3 < page_captures * 2, "{copy_captures} of {page_captures}");
}

#[test]
fn half_page_chain_captures_only_missing_tiles_and_survives_selection_change() {
    use layer_render::CanvasRenderer;
    let extent = [1536u32, 1024u32];
    let mut doc = paint_document(extent, "half-page-chain");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 400 && x < 1100 && y > 200 && y < 800 { [210, 80, 50, 255] } else { [240, 240, 240, 255] }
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
    let drive = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> (layer_render::Look, u64) {
        let before = crate::test_support::PassCounts::snapshot();
        r.prepare_look(Some(req));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        let look = loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                break look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        (look, crate::test_support::PassCounts::snapshot().delta(before).capture_regions)
    };
    let make_req = |id: u64, src: &layer_render::RegionSource, region: [u32; 4], side: u32, prev: Option<Arc<layer_core::Selection>>| {
        layer_render::LookRequest {
            id,
            stroke: 500,
            source: src.clone(),
            region,
            side,
            points: Arc::from([layer_render::SnapPoint { x: (region[0] + region[2] / 2) as f32, y: (region[1] + region[3] / 2) as f32, adding: true }]),
            marks: Arc::from([]),
            previous: prev,
        }
    };

    let (l1, c1) = drive(&mut r, &make_req(501, &source, [0, 0, 1024, 1024], 256, None));
    assert!(l1.guesses.is_some());
    assert_eq!(c1, 16, "first 1024x1024 square must capture its 16 tiles");

    let (l2, c2) = drive(&mut r, &make_req(502, &source, [256, 0, 1024, 1024], 256, None));
    assert!(l2.guesses.is_some());
    assert_eq!(c2, 4, "second square must capture only its 4 missing tiles, got {c2}");

    let (l3, c3) = drive(&mut r, &make_req(503, &source, [512, 0, 1024, 1024], 256, None));
    assert!(l3.guesses.is_some());
    assert_eq!(c3, 4, "third square must capture only its 4 missing tiles, got {c3}");

    let (l4, c4) = drive(&mut r, &make_req(504, &source, [0, 0, 1536, 1024], 384, None));
    assert!(l4.guesses.is_some());
    assert_eq!(c4, 0, "full-page 4x square after all tiles are filled must capture 0 tiles, got {c4}");

    let sel = Arc::new(layer_core::Selection::full());
    let edit = doc.selection_edit(layer_core::SelectionTarget::Current, (*sel).clone()).unwrap();
    doc.apply(edit).unwrap();
    crate::test_support::submit_settled(&mut r, packet(doc.scene(), extent));
    r.set_selection_outline(Some(&sel)).unwrap();
    let sel_source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let (l5, c5) = drive(&mut r, &make_req(505, &sel_source, [0, 0, 1024, 1024], 128, Some(sel)));
    assert!(l5.guesses.is_some());
    assert_eq!(c5, 0, "changing selection must keep the half-size copy (0 captures), got {c5}");

    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [40, 120, 200, 255]));
    crate::test_support::submit_settled(&mut r, packet(doc.scene(), extent));
    let edited_source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let (l6, c6) = drive(&mut r, &make_req(506, &edited_source, [0, 0, 1024, 1024], 256, None));
    assert!(l6.guesses.is_some());
    assert_eq!(c6, 16, "editing the picture must empty the half-size copy and recapture 16 tiles, got {c6}");

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    assert_eq!(r.look_storage_bytes(), 0, "putting Snap away must free the half-size copy and kept readings");
    assert_eq!(r.factory.memory_budget().snapshot().reserved_bytes, 0);
}

#[test]
fn half_page_refused_memory_still_answers_and_evicts_before_kept_readings() {
    use layer_render::CanvasRenderer;
    let extent = [1024u32, 1024u32];
    let mut doc = paint_document(extent, "half-page-budget");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 256 && x < 768 && y > 256 && y < 768 { [220, 70, 40, 255] } else { [240, 240, 240, 255] }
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
    let budget = r.factory.memory_budget().clone();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let req1 = layer_render::LookRequest {
        id: 601,
        stroke: 600,
        source: source.clone(),
        region: [0, 0, 1024, 1024],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 512.0, y: 512.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let peak = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req1, true, capture_page);
    let headroom = budget.import_headroom_bytes();
    assert!(headroom > peak + 256 * 1024);
    let squeeze = budget.admit_import(headroom - peak - 128 * 1024).unwrap();
    r.prepare_look(Some(&req1));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let look1 = loop {
        assert!(std::time::Instant::now() < deadline, "refused half-page fallback timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(look1.guesses.is_some(), "refused half-page budget must still answer from full-size page tiles");
    drop(squeeze);

    let req2 = layer_render::LookRequest { id: 602, region: [0, 0, 1024, 1024], side: 128, ..req1 };
    r.prepare_look(Some(&req2));
    let look2 = loop {
        assert!(std::time::Instant::now() < deadline, "second look timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(look2.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 2);
    let bytes_before = r.look_storage_bytes();
    let mut tries = 0usize;
    assert!(r.retry_evicting_look(None, |_| { tries += 1; (tries > 1).then_some(()) }).is_some());
    assert_eq!(
        r.network_work.look_readings.len(),
        2,
        "first memory eviction must give back the half-size copy before any kept reading"
    );
    assert!(r.look_storage_bytes() < bytes_before);
}

#[test]
fn snap_correction_looks_reuse_resident_pixel_buffer_without_cpu_uploads() {
    use layer_render::CanvasRenderer;
    let extent = [1024u32, 1024u32];
    let mut doc = paint_document(extent, "snap-correction-resident-prev");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 200 && x < 820 && y > 200 && y < 820 { [210, 80, 50, 255] } else { [240, 240, 240, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });

    let rect = layer_core::Selection::polygon(vec![
        layer_core::Point { x: 128., y: 128. },
        layer_core::Point { x: 896., y: 128. },
        layer_core::Point { x: 896., y: 896. },
        layer_core::Point { x: 128., y: 896. },
    ])
    .unwrap();
    let mut paint_req = layer_render::SelectionPaint {
        id: 700,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.0,
        gradient: None,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        dabs: Vec::new(),
        enclosed: Some(Arc::new(rect)),
        area: None,
        finish: true,
        restart: false,
    };
    while !r.paint_selection(&paint_req).unwrap() {
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let painted = crate::test_support::wait_until("resident selection capture", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(painted.changed, "initial resident selection must be captured and cached");
    let resident_pixels = painted.pixels;
    let sel_identity = Arc::new(layer_core::Selection::pixels(resident_pixels.clone()));
    let sel_translated = Arc::new(sel_identity.transformed(layer_core::Affine::translation(layer_core::Point { x: 32.0, y: -16.0 })).unwrap());
    let sel_inverted = Arc::new(layer_core::Selection { inverted: true, ..(*sel_identity).clone() });
    let sel_scaled = Arc::new(
        sel_identity
            .transformed(layer_core::Affine([0.5, 0.0, 0.0, 0.5, 0.0, 0.0]))
            .unwrap(),
    );
    paint_req.finish = false;
    drop(paint_req);

    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let drive = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> layer_render::Look {
        r.prepare_look(Some(req));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                return look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };

    let before = crate::test_support::PassCounts::snapshot();
    let req1 = layer_render::LookRequest {
        id: 701,
        stroke: 701,
        source: source.clone(),
        region: [0, 0, 1024, 1024],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 512.0, y: 512.0, adding: false }]),
        marks: Arc::from([]),
        previous: Some(sel_identity.clone()),
    };
    let l1 = drive(&mut r, &req1);
    let req2 = layer_render::LookRequest { id: 702, region: [0, 0, 1024, 1024], side: 384, ..req1.clone() };
    let l2 = drive(&mut r, &req2);
    let req3 = layer_render::LookRequest { id: 703, previous: Some(sel_translated), ..req1.clone() };
    let l3 = drive(&mut r, &req3);
    let req4 = layer_render::LookRequest { id: 704, previous: Some(sel_inverted), ..req1.clone() };
    let l4 = drive(&mut r, &req4);
    let req5 = layer_render::LookRequest { id: 705, previous: Some(sel_scaled.clone()), ..req1.clone() };
    let l5 = drive(&mut r, &req5);
    let req6 = layer_render::LookRequest { id: 706, region: [0, 0, 1024, 1024], side: 384, previous: Some(sel_scaled.clone()), ..req1.clone() };
    let l6 = drive(&mut r, &req6);
    let sel_scaled_odd_inv = Arc::new(layer_core::Selection {
        inverted: true,
        ..sel_identity
            .transformed(layer_core::Affine([0.5, 0.0, 0.0, 0.5, 0.5, 0.0]))
            .unwrap()
    });
    let req7 = layer_render::LookRequest { id: 707, stroke: 707, previous: Some(sel_scaled_odd_inv.clone()), ..req1.clone() };
    let l7 = drive(&mut r, &req7);
    let paint_req = layer_render::SelectionPaint {
        id: 708,
        before: sel_scaled_odd_inv.clone(),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.0,
        gradient: None,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        dabs: vec![],
        enclosed: None,
        area: None,
        finish: false,
        restart: false,
    };
    while !r.paint_selection(&paint_req).unwrap() {
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    assert!(r.selection_painter.as_ref().and_then(|p| p.active.as_ref()).is_some_and(|a| a.before_resolved));
    let req8 = layer_render::LookRequest { id: 708, stroke: 708, previous: Some(sel_scaled_odd_inv), ..req1 };
    let l8 = drive(&mut r, &req8);
    let counts = crate::test_support::PassCounts::snapshot().delta(before);

    assert_eq!(
        counts.selection_cpu_alloc, 0,
        "correction looks on resident paged selection must pack 0 CPU bytes, got {}",
        counts.selection_cpu_alloc
    );
    assert_eq!(counts.selection_gpu_write, 0, "correction looks must upload 0 selection bytes");
    let p1 = l1.previous.as_ref().expect("previous grid 1");
    let p2 = l2.previous.as_ref().expect("previous grid 2");
    let p3 = l3.previous.as_ref().expect("previous grid 3");
    let p4 = l4.previous.as_ref().expect("previous grid 4");
    let p5 = l5.previous.as_ref().expect("previous grid 5");
    let p6 = l6.previous.as_ref().expect("previous grid 6");
    let p7 = l7.previous.as_ref().expect("previous grid 7");
    let p8 = l8.previous.as_ref().expect("previous grid 8");
    assert!(p1[32 * 64 + 32] > 0.9 && p1[2 * 64 + 2] < 0.1, "identity center selected, corner clear");
    assert!(p2[48 * 96 + 48] > 0.9 && p2[2 * 96 + 2] < 0.1, "384 look center selected, corner clear");
    assert!(p3[32 * 64 + 9] < 0.1 && p3[32 * 64 + 57] > 0.9, "translated selection shifts by (+32, -16)");
    assert!(p4[32 * 64 + 32] < 0.1 && p4[2 * 64 + 2] > 0.9, "inverted selection flips center and corner");
    assert!(p5[16 * 64 + 16] > 0.9 && p5[48 * 64 + 48] < 0.1, "half-scale selection maps [128..896] to [64..448]");
    assert!(p6[24 * 96 + 24] > 0.9 && p6[72 * 96 + 72] < 0.1, "384 half-scale look maps [128..896] to [64..448]");
    assert!(p8 == p7, "look before and during painting must give the exact same previous grid for inverted odd-edge half-scale selection");
}

#[test]
fn half_page_skips_when_capture_headroom_tight_and_evicts_under_mid_look_and_readback_pressure() {
    use layer_render::CanvasRenderer;
    let extent = [1024u32, 1024u32];
    let mut doc = paint_document(extent, "half-page-spare-budget");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 256 && x < 768 && y > 256 && y < 768 { [220, 70, 40, 255] } else { [240, 240, 240, 255] }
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
    let budget = r.factory.memory_budget().clone();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let half_bytes = 512u64 * 512 * 4;
    let make_req = |id: u64, side: u32| layer_render::LookRequest {
        id,
        stroke: id,
        source: source.clone(),
        region: [0, 0, 1024, 1024],
        side,
        points: Arc::from([layer_render::SnapPoint { x: 512.0, y: 512.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let req1 = make_req(801, 256);
    let peak = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req1, true, capture_page);
    let headroom = budget.import_headroom_bytes();
    assert!(headroom > peak + half_bytes + 256 * 1024 * 1024);
    let squeeze = budget.admit_import(headroom - peak - half_bytes - 512 * 1024).unwrap();
    r.prepare_look(Some(&req1));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let look1 = loop {
        assert!(std::time::Instant::now() < deadline, "tight-headroom look timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(look1.guesses.is_some(), "tight headroom must still answer");
    assert!(
        r.network_work.half_page.is_none(),
        "half-page copy must be skipped when remaining headroom would fall below 256 MiB capture limit"
    );
    drop(squeeze);

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    let req2 = make_req(802, 256);
    r.prepare_look(Some(&req2));
    r.try_start_look();
    assert!(r.network_work.half_page.is_some(), "ample headroom must admit half-page copy");
    let mut pressured = None;
    let look2 = loop {
        assert!(std::time::Instant::now() < deadline, "mid-look pressure timed out");
        if pressured.is_none()
            && let Some(super::reading::ActiveJob::Look(job)) = &r.network_work.active
            && let super::reading::LookState::Reading(rjob) = &job.state
            && !rjob.run.steps.iter().any(|s| {
                matches!(s, super::steps::Step::FillHalfTile { .. })
                    || matches!(s, super::steps::Step::Work(w) if matches!(w.kind, super::steps::WorkKind::PreprocessHalf { .. }))
            })
        {
            let other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
            let over = budget.import_headroom_bytes().saturating_add(512 * 1024);
            other.report(layer_core::MemoryReport { ram_bytes: over, pinned_ram_bytes: over, ..Default::default() });
            pressured = Some(other);
        }
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(pressured.is_some(), "test must apply pressure after half-page sampling finishes");
    assert!(look2.guesses.is_some(), "mid-look RAM pressure must evict unused half-page copy and succeed");
    assert!(r.network_work.half_page.is_none(), "half-page copy must have been evicted to keep reading");
    drop(pressured);

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    let req3 = make_req(803, 256);
    r.prepare_look(Some(&req3));
    let look3 = loop {
        assert!(std::time::Instant::now() < deadline, "readback setup look timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert!(look3.guesses.is_some() && r.network_work.half_page.is_some());
    crate::test_support::complete(&r);

    let paint_req = layer_render::SelectionPaint {
        id: 804,
        before: Arc::new(layer_core::Selection::empty()),
        mode: layer_render::SelectionPaintMode::Add,
        opacity: 1.0,
        gray: 0.0,
        gradient: None,
        style: crate::tests::test_style(layer_core::BrushExecution::Dry),
        dabs: vec![{
            let mut d = crate::layer_tests::dab([1.; 4]);
            d.center = layer_core::Point { x: 100., y: 100. };
            d.radii = [20.; 2];
            d
        }],
        enclosed: None,
        area: None,
        finish: true,
        restart: false,
    };
    let readback_other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let tighten = budget.import_headroom_bytes().saturating_sub(32 * 1024);
    readback_other.report(layer_core::MemoryReport { ram_bytes: tighten, pinned_ram_bytes: tighten, ..Default::default() });
    assert!(r.network_work.half_page.is_some());
    while !r.paint_selection(&paint_req).unwrap() {
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let _ = r.device.wait_queue();
    let maps_before = crate::test_support::PassCounts::snapshot();
    let wait_deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let captured = loop {
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(res) = r.take_selection_paint() {
            break res;
        }
        assert!(
            std::time::Instant::now() < wait_deadline,
            "readback must evict half-page copy immediately instead of stalling on WaitRam"
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    let evict_maps = crate::test_support::PassCounts::snapshot().delta(maps_before).selection_readback_maps;
    drop(readback_other);
    let reply = captured.expect("readback must evict half-page copy before refusing a 64 KiB page");
    assert!(reply.changed);
    assert!(r.network_work.half_page.is_none(), "half-page copy must be evicted to satisfy selection readback");
    assert_eq!(evict_maps, 1, "readback eviction must map the buffer once after freeing memory, not per attempt");

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    let refuse_other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let tighten2 = budget.import_headroom_bytes().saturating_sub(32 * 1024);
    refuse_other.report(layer_core::MemoryReport { ram_bytes: tighten2, pinned_ram_bytes: tighten2, ..Default::default() });
    let paint_req2 = layer_render::SelectionPaint { id: 805, ..paint_req };
    while !r.paint_selection(&paint_req2).unwrap() {
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let _ = r.device.wait_queue();
    let maps_before2 = crate::test_support::PassCounts::snapshot();
    let refused = loop {
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(res) = r.take_selection_paint() {
            break res;
        }
        assert!(std::time::Instant::now() < deadline, "terminal readback refusal timed out");
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    let refuse_maps = crate::test_support::PassCounts::snapshot().delta(maps_before2).selection_readback_maps;
    drop(refuse_other);
    assert_eq!(refused.unwrap_err(), GpuRasterError::StrokeMemory);
    assert_eq!(refuse_maps, 0, "terminal readback refusal with nothing to evict must not re-map the buffer on poll");
}

#[test]
fn warm_half_page_is_released_when_capture_headroom_tight_for_next_stroke() {
    use layer_core::authored::*;
    use layer_render::CanvasRenderer;
    let extent = [2048u32, 2048u32];
    let mut artwork = Artwork::new(extent).unwrap();
    let image = Image::new(layer_core::color::source::rgba8_source([256; 2], |x, y| {
        if (x as f32 - 128.).hypot(y as f32 - 128.) < 70. { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
    }));
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    let mut object = ImageObject::new(image);
    object.interpolation = ImageInterpolation::Nearest;
    object.affine = Affine64([f64::from(extent[0]) / 256., 0., 0., f64::from(extent[1]) / 256., 0., 0.]);
    let object = artwork.objects.insert(PortableId::random(), object).unwrap();
    let owner = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Objects(object), "Image")).unwrap();
    artwork.stacks.get_mut(stack).unwrap().entries.push(owner);
    let doc = layer_core::Document::from_artwork(artwork).unwrap();

    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), [256, 256]) });
    r.document_extent = extent;
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let budget = r.factory.memory_budget().clone();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let drive = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> layer_render::Look {
        r.prepare_look(Some(req));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                return look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };

    let req_a = layer_render::LookRequest {
        id: 810,
        stroke: 810,
        source: source.clone(),
        region: [0, 0, 1024, 1024],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 512.0, y: 512.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let look_a = drive(&mut r, &req_a);
    assert!(look_a.guesses.is_some());
    assert!(r.network_work.half_page.is_some(), "stroke A must retain the warm half-page copy");
    let _ = r.device.wait_queue();

    let req_b = layer_render::LookRequest {
        id: 811,
        stroke: 811,
        source,
        region: [1024, 1024, 1024, 1024],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 1536.0, y: 1536.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let peak_b = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req_b, true, capture_page);
    let other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let squeeze = budget.import_headroom_bytes().saturating_sub(peak_b + 512 * 1024);
    other.report(layer_core::MemoryReport { ram_bytes: squeeze, pinned_ram_bytes: squeeze, ..Default::default() });
    let look_b = drive(&mut r, &req_b);
    drop(other);
    assert!(look_b.guesses.is_some(), "stroke B must release the warm half-page copy when headroom is P + 512 KiB and answer its first look");
    assert!(r.network_work.half_page.is_none(), "warm half-page copy must be released when capture headroom is below 256 MiB");
}

#[test]
fn warm_half_page_covering_next_look_is_kept_below_capture_limit() {
    use layer_render::CanvasRenderer;
    let extent = [1536u32, 1536u32];
    let mut doc = paint_document(extent, "warm-half-page-covered");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 384 && x < 1152 && y > 384 && y < 1152 { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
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
    let budget = r.factory.memory_budget().clone();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let drive = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> layer_render::Look {
        r.prepare_look(Some(req));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
        loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                return look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };

    let req_a = layer_render::LookRequest {
        id: 820,
        stroke: 820,
        source: source.clone(),
        region: [0, 0, 1536, 1536],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 768.0, y: 768.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let look_a = drive(&mut r, &req_a);
    assert!(look_a.guesses.is_some());
    assert!(r.network_work.half_page.is_some(), "full-page first look must populate the half-page copy");
    let _ = r.device.wait_queue();

    let req_b = layer_render::LookRequest {
        id: 821,
        stroke: 821,
        source,
        region: [0, 0, 1280, 1280],
        side: 256,
        points: Arc::from([layer_render::SnapPoint { x: 640.0, y: 640.0, adding: false }]),
        marks: Arc::from([]),
        previous: None,
    };
    let peak_b = super::reading::look_peak_bytes(pipelines(&r.device).elem_bytes(), &req_b, true, capture_page);
    let other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let squeeze = budget.import_headroom_bytes().saturating_sub(peak_b + 64 * 1024 * 1024);
    other.report(layer_core::MemoryReport { ram_bytes: squeeze, pinned_ram_bytes: squeeze, ..Default::default() });
    let before = crate::test_support::PassCounts::snapshot();
    let look_b = drive(&mut r, &req_b);
    let captured_tiles = crate::test_support::PassCounts::snapshot().delta(before).capture_regions;
    drop(other);
    assert!(look_b.guesses.is_some(), "covered smaller look must succeed below the capture limit");
    assert_eq!(captured_tiles, 0, "covered half-page copy must answer with zero new tile captures");
    assert!(r.network_work.half_page.is_some(), "warm half-page copy covering all tiles must not be discarded");
}

#[test]
fn pre_read_whole_page_without_gesture_reuses_reading_and_half_page_on_next_stroke_and_idles_when_done() {
    use layer_render::CanvasRenderer;
    let extent = [1600u32, 1600u32];
    let mut doc = paint_document(extent, "pre-read-whole-page");
    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |x, y| {
            if x > 400 && x < 1200 && y > 400 && y < 1200 { [210, 80, 50, 255] } else { [240, 240, 240, 255] }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait);

    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let drive = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> layer_render::Look {
        loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                return look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };

    let pre = layer_render::LookRequest {
        id: 830,
        stroke: 0,
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        side: 384,
        points: Arc::from([]),
        marks: Arc::from([]),
        previous: None,
    };
    r.prepare_look(Some(&pre));
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Work, "pre-read must ask for frames without a gesture");
    loop {
        assert!(std::time::Instant::now() < deadline, "pre-read timed out");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        assert!(r.take_look().is_none(), "pre-read must not emit an unused answer");
        if r.look_outstanding().is_none() && r.network_work.active.is_none() {
            crate::test_support::complete(&r);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(r.network_work.look_readings.len(), 1);
    assert!(r.network_work.half_page.is_some(), "pre-read must populate half-page copy");
    assert_eq!(r.look_outstanding(), None, "no look work remains after pre-read completes");
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait, "nothing asks for frames after pre-read is done");

    let [w4, h4] = layer_render::look_cells(extent[0], extent[1], 384);
    let mut marks = vec![[0.0f32; 2]; (w4 * h4) as usize];
    marks[(h4 / 2 * w4 + w4 / 2) as usize] = [1.0, 0.0];
    let stroke1 = layer_render::LookRequest {
        id: 831,
        stroke: 1,
        source: source.clone(),
        region: [0, 0, extent[0], extent[1]],
        side: 384,
        points: Arc::from([layer_render::SnapPoint { x: 800.0, y: 800.0, adding: true }]),
        marks: marks.into(),
        previous: None,
    };
    let before = crate::test_support::PassCounts::snapshot();
    r.prepare_look(Some(&stroke1));
    r.try_start_look();
    assert!(
        matches!(&r.network_work.active, Some(super::reading::ActiveJob::Look(job)) if matches!(job.state, super::reading::LookState::Answer { .. })),
        "first stroke after pre-read must start directly from the kept reading"
    );
    let look1 = drive(&mut r, &stroke1);
    let captures_page = crate::test_support::PassCounts::snapshot().delta(before).capture_regions;
    assert!(look1.guesses.is_some());
    assert_eq!(captures_page, 0, "reused reading must capture zero tiles");
    assert_eq!(r.network_work.look_readings.len(), 1);
    assert!(r.network_work.half_page.is_some(), "half-page copy must survive into stroke 1");

    let sub = layer_render::LookRequest {
        id: 832,
        stroke: 1,
        source,
        region: [0, 0, 1536, 1536],
        side: 384,
        points: Arc::from([layer_render::SnapPoint { x: 800.0, y: 800.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let before_sub = crate::test_support::PassCounts::snapshot();
    r.prepare_look(Some(&sub));
    let look2 = drive(&mut r, &sub);
    let captures_sub = crate::test_support::PassCounts::snapshot().delta(before_sub).capture_regions;
    assert!(look2.guesses.is_some());
    assert_eq!(captures_sub, 0, "sub-view on stroke 1 must reuse half-page copy from stroke-0 pre-read");
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait);
}

#[test]
fn last_look_is_evicted_before_640_page_reading_under_memory_pressure() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let make_req = |id: u64, region: [u32; 4], side: u32| layer_render::LookRequest {
        id,
        stroke: 1,
        source: source.clone(),
        region,
        side,
        points: Arc::from([layer_render::SnapPoint { x: 160.0, y: 120.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let page = [0, 0, extent[0], extent[1]];
    let closer = [40, 20, 240, 200];
    let last_crop = [20, 10, extent[0] - 40, extent[1] - 20];
    let next_crop = [60, 30, 200, 180];

    assert!(drive_look(&mut r, &make_req(840, page, 640)).guesses.is_some());
    assert!(drive_look(&mut r, &make_req(841, closer, 384)).guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 2);

    let eb = pipelines(&r.device).elem_bytes();
    let capture_page = crate::texture_bytes_for(
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 },
        1,
        wgpu::TextureDimension::D2,
        r.device.working_format(),
    );
    let budget = r.factory.memory_budget().clone();
    let req_last = make_req(842, last_crop, 768);
    let peak_last = super::reading::look_peak_bytes(eb, &req_last, true, capture_page);
    let squeeze_last = budget.admit_import(budget.import_headroom_bytes() - (peak_last - 4096)).unwrap();
    let refused_last = drive_look(&mut r, &req_last);
    drop(squeeze_last);
    assert!(refused_last.guesses.is_none(), "short-lived 768 last look over budget must refuse");
    assert_eq!(r.network_work.look_readings.len(), 2, "768 last look refusal must keep both 640 page and 384 finding readings");
    assert!(r.network_work.look_readings.iter().any(|k| k.reading.region == page && k.reading.side == 640));

    assert!(drive_look(&mut r, &make_req(843, last_crop, 768)).guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 3);
    let last_kept_bytes = r.network_work.look_readings[2].reading.retained_bytes();
    let req_next = make_req(844, next_crop, 384);
    let peak_next = super::reading::look_peak_bytes(eb, &req_next, true, capture_page);
    let squeeze_next = budget.admit_import(budget.import_headroom_bytes() - (peak_next - last_kept_bytes / 2)).unwrap();
    let next_look = drive_look(&mut r, &req_next);
    drop(squeeze_next);
    assert!(next_look.guesses.is_some(), "evicting the short-lived 768 last look must let the next finding look succeed");
    assert!(
        r.network_work.look_readings.iter().any(|k| k.reading.region == page && k.reading.side == 640),
        "640 whole-page reading must survive when a short-lived 768 last look can be evicted"
    );
    assert!(
        r.network_work.look_readings.iter().all(|k| k.reading.side != 768),
        "short-lived 768 last look must be evicted before the older 640 whole-page reading"
    );
}

#[test]
fn in_progress_page_read_ahead_survives_first_stroke_without_restarting_encoder() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let page = [0, 0, extent[0], extent[1]];
    let pre = layer_render::LookRequest {
        id: 850,
        stroke: 0,
        source: source.clone(),
        region: page,
        side: 640,
        points: Arc::from([]),
        marks: Arc::from([]),
        previous: None,
    };
    let start_passes = r.metrics.command_passes;
    r.prepare_look(Some(&pre));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    let mid_passes = loop {
        assert!(std::time::Instant::now() < deadline, "pre-read never reached mid-reading");
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(super::reading::ActiveJob::Look(job)) = &r.network_work.active
            && let super::reading::LookState::Reading(rjob) = &job.state
            && rjob.completed_passes >= rjob.total_passes / 4
            && !rjob.run.steps.is_empty()
        {
            break rjob.completed_passes;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };

    let [w4, h4] = layer_render::look_cells(extent[0], extent[1], 640);
    let mut marks = vec![[0.0f32; 2]; (w4 * h4) as usize];
    marks[(h4 / 2 * w4 + w4 / 2) as usize] = [1.0, 0.0];
    let stroke1 = layer_render::LookRequest {
        id: 851,
        stroke: 1,
        source,
        region: page,
        side: 640,
        points: Arc::from([layer_render::SnapPoint { x: 160.0, y: 120.0, adding: true }]),
        marks: marks.into(),
        previous: None,
    };
    let before_stroke = crate::test_support::PassCounts::snapshot();
    r.prepare_look(Some(&stroke1));
    assert!(
        matches!(
            &r.network_work.active,
            Some(super::reading::ActiveJob::Look(job))
                if matches!(&job.state, super::reading::LookState::Reading(rjob) if rjob.completed_passes == mid_passes)
        ),
        "first stroke asking for the same page and side must continue the running read-ahead instead of cancelling it"
    );

    let mut restarted_reading = false;
    let look = loop {
        assert!(std::time::Instant::now() < deadline, "first stroke look after mid-read-ahead timed out");
        r.step_object_prefetch().unwrap();
        if let Some(super::reading::ActiveJob::Look(job)) = &r.network_work.active
            && let super::reading::LookState::Reading(rjob) = &job.state
            && rjob.completed_passes < mid_passes
        {
            restarted_reading = true;
        }
        r.compilation.drive();
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(look) = r.take_look() && look.id == stroke1.id {
            break look;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    let continued_passes = r.metrics.command_passes - start_passes;
    let captures_after_stroke = crate::test_support::PassCounts::snapshot().delta(before_stroke).capture_regions;
    assert!(!restarted_reading, "encoder reading must not restart after first stroke arrives");
    assert_eq!(captures_after_stroke, 0, "continuing read-ahead must not recapture tiles");
    assert_eq!(look.id, stroke1.id);
    assert!(look.guesses.is_some());
    assert_eq!(r.network_work.look_readings.len(), 1);
    assert_eq!(r.network_work.look_readings[0].reading.side, 640);

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    let solo_start = r.metrics.command_passes;
    let solo_look = drive_look(&mut r, &layer_render::LookRequest { id: 852, stroke: 2, ..stroke1 });
    let solo_passes = r.metrics.command_passes - solo_start;
    assert!(solo_look.guesses.is_some());
    assert!(
        continued_passes < solo_passes + (mid_passes as u64 / 2),
        "continued read-ahead ran too many encoder passes ({continued_passes} vs solo {solo_passes}, mid={mid_passes})"
    );
}

#[test]
fn look_reuses_previous_hint_per_reading_and_idle_prepares_it_without_answer() {
    use layer_render::CanvasRenderer;
    let (doc, extent) = make_look_scene_doc();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    })
    .unwrap();
    r.load_object_weights(Arc::from(shipped_selection_weights())).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let budget = r.factory.memory_budget().clone();
    let make_sel = |rect: [u32; 4]| -> Arc<layer_core::Selection> {
        let stride = extent[0].div_ceil(4);
        let mut words = vec![0u32; (stride * extent[1]) as usize];
        for y in rect[1]..rect[3] {
            for x in rect[0]..rect[2] {
                words[(y * stride + x / 4) as usize] |= 255u32 << ((x % 4) * 8);
            }
        }
        Arc::new(layer_core::Selection::pixels(Arc::new(
            layer_core::SelectionPixels::bytes(extent, rect, words).unwrap(),
        )))
    };
    let sel_a = make_sel([48, 32, 180, 176]);
    let sel_b = make_sel([120, 64, 272, 208]);
    let page = [0, 0, extent[0], extent[1]];
    let closer = [40, 20, 240, 200];
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);

    let drive_idle = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> (bool, bool) {
        r.prepare_look(Some(req));
        let (mut saw_reading, mut saw_answer) = (false, false);
        loop {
            assert!(std::time::Instant::now() < deadline, "idle look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            if let Some(super::reading::ActiveJob::Look(job)) = &r.network_work.active {
                match job.state {
                    super::reading::LookState::Reading(_) => saw_reading = true,
                    super::reading::LookState::Answer { .. } | super::reading::LookState::Readback(_) => saw_answer = true,
                    super::reading::LookState::PreparePrevious => {}
                }
            }
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if r.take_look().is_some() {
                saw_answer = true;
            }
            if r.look_outstanding().is_none() && r.network_work.active.is_none() {
                crate::test_support::complete(r);
                return (saw_reading, saw_answer);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let drive_tracked = |r: &mut WgpuRasterizer, req: &layer_render::LookRequest| -> (layer_render::Look, bool) {
        r.prepare_look(Some(req));
        let mut saw_prepare = false;
        let look = loop {
            assert!(std::time::Instant::now() < deadline, "look {} timed out", req.id);
            r.step_object_prefetch().unwrap();
            if matches!(
                &r.network_work.active,
                Some(super::reading::ActiveJob::Look(job)) if matches!(job.state, super::reading::LookState::PreparePrevious)
            ) {
                saw_prepare = true;
            }
            r.compilation.drive();
            let _ = r.device.poll(wgpu::PollType::Poll);
            if let Some(look) = r.take_look() {
                crate::test_support::complete(r);
                break look;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        (look, saw_prepare)
    };
    let kept_hint = |r: &WgpuRasterizer, region: [u32; 4], side: u32| -> wgpu::Buffer {
        r.network_work
            .look_readings
            .iter()
            .find(|k| k.reading.region == region && k.reading.side == side)
            .and_then(|k| k.previous.as_ref())
            .expect("kept reading must cache previous hint")
            .1
            .clone()
    };

    let pre_a = layer_render::LookRequest {
        id: 860,
        stroke: 0,
        source: source.clone(),
        region: page,
        side: 640,
        points: Arc::from([]),
        marks: Arc::from([]),
        previous: Some(sel_a.clone()),
    };
    let (saw_reading_0, saw_answer_0) = drive_idle(&mut r, &pre_a);
    assert!(saw_reading_0, "cold idle read-ahead must read the whole page");
    assert!(!saw_answer_0, "idle read-ahead must not run an unused answer pass");
    assert!(r.take_look().is_none());
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait);
    assert_eq!(r.network_work.look_readings.len(), 1);
    let page_hint_a = kept_hint(&r, page, 640);
    let [pw4, ph4] = layer_render::look_cells(extent[0], extent[1], 640);
    let page_hint_bytes = u64::from(pw4) * u64::from(ph4) * 4;
    let expected_kept = r.network_work.look_readings[0].reading.retained_bytes() + page_hint_bytes;
    assert_eq!(r.look_storage_bytes(), expected_kept, "cached previous hint bytes must be counted with its reading");
    assert_eq!(budget.snapshot().reserved_bytes, expected_kept);

    let req_page_1 = layer_render::LookRequest {
        id: 861,
        stroke: 1,
        source: source.clone(),
        region: page,
        side: 640,
        points: Arc::from([layer_render::SnapPoint { x: 160.0, y: 120.0, adding: true }]),
        marks: Arc::from([]),
        previous: Some(Arc::new((*sel_a).clone())),
    };
    let req_page_2 = layer_render::LookRequest {
        id: 862,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 125.0, adding: true }]),
        previous: Some(Arc::new((*sel_a).clone())),
        ..req_page_1.clone()
    };
    let (page_1, prep_p1) = drive_tracked(&mut r, &req_page_1);
    assert_eq!(kept_hint(&r, page, 640), page_hint_a, "first question after idle read-ahead must keep the same hint buffer");
    let (page_2, prep_p2) = drive_tracked(&mut r, &req_page_2);
    assert_eq!(kept_hint(&r, page, 640), page_hint_a, "second question with same selection stamp must keep the same hint buffer");
    assert!(!prep_p1 && !prep_p2);
    assert!(page_1.guesses.is_some() && page_2.guesses.is_some());

    let req_closer_1 = layer_render::LookRequest {
        id: 863,
        stroke: 1,
        source: source.clone(),
        region: closer,
        side: 384,
        points: Arc::from([layer_render::SnapPoint { x: 160.0, y: 120.0, adding: true }]),
        marks: Arc::from([]),
        previous: Some(Arc::new((*sel_a).clone())),
    };
    let (closer_1, _) = drive_tracked(&mut r, &req_closer_1);
    assert!(closer_1.guesses.is_some());
    let closer_hint_a = kept_hint(&r, closer, 384);
    assert_ne!(closer_hint_a, page_hint_a, "different region and side must build its own hint buffer");

    let req_closer_2 = layer_render::LookRequest {
        id: 864,
        points: Arc::from([layer_render::SnapPoint { x: 170.0, y: 125.0, adding: true }]),
        previous: Some(Arc::new((*sel_a).clone())),
        ..req_closer_1.clone()
    };
    let (closer_2, prep_c2) = drive_tracked(&mut r, &req_closer_2);
    assert!(!prep_c2);
    assert_eq!(kept_hint(&r, closer, 384), closer_hint_a, "second question on closer view must reuse the same hint buffer");

    let req_closer_b = layer_render::LookRequest {
        id: 865,
        stroke: 2,
        previous: Some(sel_b.clone()),
        ..req_closer_2.clone()
    };
    let (closer_b, _) = drive_tracked(&mut r, &req_closer_b);
    assert!(closer_b.guesses.is_some());
    let closer_hint_b = kept_hint(&r, closer, 384);
    assert_ne!(closer_hint_b, closer_hint_a, "changed selection on same reading must build a new hint buffer");
    assert_ne!(closer_b.previous, closer_2.previous);

    let pre_b = layer_render::LookRequest { id: 866, previous: Some(sel_b.clone()), ..pre_a };
    let (saw_reading_b, saw_answer_b) = drive_idle(&mut r, &pre_b);
    assert!(!saw_reading_b, "idle hint refresh for new selection must not re-read the picture");
    assert!(!saw_answer_b, "idle hint refresh must not run an unused answer pass");
    assert_eq!(r.frame_demand(), layer_render::FrameDemand::Wait);
    let page_hint_b = kept_hint(&r, page, 640);
    assert_ne!(page_hint_b, page_hint_a, "idle hint refresh must replace the page hint buffer");

    let req_page_b = layer_render::LookRequest {
        id: 867,
        stroke: 3,
        previous: Some(Arc::new((*sel_b).clone())),
        ..req_page_1.clone()
    };
    let (page_b, prep_pb) = drive_tracked(&mut r, &req_page_b);
    assert!(!prep_pb);
    assert_eq!(kept_hint(&r, page, 640), page_hint_b, "stroke after idle hint refresh must reuse the refreshed page hint buffer");

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    assert_eq!(r.look_storage_bytes(), 0, "clearing readings must release cached previous hints");
    assert_eq!(budget.snapshot().reserved_bytes, 0);

    let fresh_page_2 = drive_look(&mut r, &layer_render::LookRequest { id: 870, stroke: 4, ..req_page_2 });
    assert_eq!(page_2.guesses, fresh_page_2.guesses);
    assert_eq!(page_2.ratings, fresh_page_2.ratings);
    assert_eq!(page_2.previous, fresh_page_2.previous);

    r.prepare_look(None);
    let _ = r.device.wait_queue();
    let fresh_page_b = drive_look(&mut r, &layer_render::LookRequest { id: 871, stroke: 5, ..req_page_b });
    assert_eq!(page_b.guesses, fresh_page_b.guesses);
    assert_eq!(page_b.ratings, fresh_page_b.ratings);
    assert_eq!(page_b.previous, fresh_page_b.previous);
}
