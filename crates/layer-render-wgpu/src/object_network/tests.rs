use super::answer::{AnswerStep, DecodeRequest, DecodedMasks, PreviousMask, PromptPoint, build_answer_steps};
use super::reading::{ReadingJob, ReadingStatus, Runner, RunnerState, preprocess_dst_range, push_neural_steps, scaled_valid_extent};
use super::steps::{ACT_NONE, Builder, Dispatch, PipeKey, RES_NONE, pipelines};
use super::weights::{FORMAT_VERSION, IMG_SIZE, MAGIC, TensorMap, Weights};
use crate::analysis_compute::{Params, buffer};
use crate::layer_tests::placement::{self, paint_document};
use crate::local_tone::read_buffer_async;
use crate::submission::CommandEncoder;
use crate::test_support::{packet, submit_ready};
use crate::{FramePacket, GpuRasterError, PAGE_SIZE, PixelRect, WgpuRasterizer, artwork};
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
    push_neural_steps(&mut Builder::new(&mut steps, &weights.tensors, eb)).unwrap();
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

#[test]
fn every_step_tensor_exists_in_weights_file() {
    let Ok(q4_path) = std::env::var("CAPY_MOBILESAM_Q4") else {
        eprintln!("skipping every_step_tensor_exists_in_weights_file: CAPY_MOBILESAM_Q4 unset");
        return;
    };
    let bytes = std::fs::read(&q4_path).expect("read weights");
    let header = Weights::parse_header(&bytes).unwrap();
    let (mut map, _) = TensorMap::parse(&bytes, &header).unwrap();
    map.verify_all_steps().unwrap();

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
    map.verify_all_steps().unwrap();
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
    let weights = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/models/selection.bin")).unwrap();
    r.load_object_weights(weights.into()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let _ = r.device.wait_queue();
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "settled terms={:?}", r.outstanding_terms());

    placement::set_source(
        &mut doc,
        layer_core::color::source::rgba8_source(extent, |_, _| [200, 80, 60, 255]),
    );
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: layer_core::SceneScope::All };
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
