use super::snap::{EdgeConfig, EdgeInputs, EdgeSolve, SnapPipelines};
use super::steps::pipelines;
use super::weights::small_shape;
use crate::{
    WgpuRasterizer,
    analysis_compute::{Params, buffer},
    layer_tests::placement,
    submission::CommandEncoder,
    test_support,
};
use layer_core::{
    Document, DocumentNames,
    authored::{PortableId, SceneScope},
    color::source::rgba8_source,
};
use layer_render::{CanvasRenderer, LookRequest, RegionSource, SnapPoint};
use std::sync::Arc;
use wgpu::util::DeviceExt;

const EDGE_CASES_BIN: &[u8] = include_bytes!("../fixtures/snap_edge_cases.bin");
const WORKING_SIDE: u32 = 1024;

pub(super) fn readback_u32_range(r: &WgpuRasterizer, src: &wgpu::Buffer, offset_words: u64, count: usize) -> Vec<u32> {
    let bytes = (count * 4) as u64;
    let staging = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("snap test readback"),
        size: bytes,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut enc = CommandEncoder::new(&r.device, &Default::default());
    enc.copy_buffer_to_buffer(src, offset_words * 4, &staging, 0, bytes);
    enc.submit(&r.queue);
    let (tx, rx) = std::sync::mpsc::channel();
    staging.slice(..).map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv().unwrap().unwrap();
    let data = staging.slice(..).get_mapped_range().unwrap();
    let out: Vec<u32> = data
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(u32::from_le_bytes)
        .collect();
    drop(data);
    staging.unmap();
    out
}

fn extract_hard_mask(r: &WgpuRasterizer, snap: &SnapPipelines, solve: &EdgeSolve, chosen: &wgpu::Buffer, w: u32, h: u32) -> Vec<bool> {
    let stride = w.div_ceil(32);
    let plane = stride * h;
    let stride4 = w.div_ceil(4);
    let settled = buffer(&r.device, 32 + u64::from(stride4) * u64::from(h) * 4, "edge test settled");
    let mut enc = CommandEncoder::new(&r.device, &Default::default());
    enc.copy_buffer_to_buffer(chosen, 0, &solve.edge_masks, u64::from(plane) * 2 * 4, u64::from(plane) * 4);
    snap.buf(
        &r.device, &mut enc, "edge_extract_coverage",
        Params { size: [w, h, w.div_ceil(16), stride], aux: [plane, stride4, 0, 0], ..Default::default() },
        [Some(&solve.tile_map), solve.pool_a.as_ref(), Some(&solve.edge_masks), Some(&settled)],
        [stride4.div_ceil(8), h.div_ceil(8)],
    );
    enc.submit(&r.queue);
    let words = readback_u32_range(r, &settled, 8, (stride4 * h) as usize);
    let mut out = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let word = words[(y * stride4 + x / 4) as usize];
            out[(y * w + x) as usize] = ((word >> ((x % 4) * 8)) & 0xff) != 0;
        }
    }
    out
}

fn noise_val(x: u32, y: u32, seed: u32) -> i32 {
    let h0 = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_442_695_041));
    let h1 = (h0 ^ (h0 >> 13)).wrapping_mul(1_274_126_177);
    ((h1 >> 24) % 25) as i32 - 12
}

struct SynthCase {
    w: u32,
    h: u32,
    rgb: Vec<[u8; 3]>,
    guess: Vec<f32>,
    add: Vec<bool>,
    sub: Vec<bool>,
}

fn make_synth_case(idx: usize) -> SynthCase {
    let (w, h) = match idx {
        0 => (96, 80),
        1 => (128, 96),
        2 => (112, 112),
        3 => (140, 88),
        4 => (1152, 72),
        _ => (64, 1152),
    };
    let n = (w * h) as usize;
    let mut rgb = Vec::with_capacity(n);
    let mut guess = Vec::with_capacity(n);
    let mut add = Vec::with_capacity(n);
    let mut sub = Vec::with_capacity(n);
    for y in 0..h {
        let yf = y as f32;
        for x in 0..w {
            let xf = x as f32;
            let nv = noise_val(x, y, idx as u32);
            let (c, g, a, s) = match idx {
                0 => {
                    let ang = (yf - 40.0).atan2(xf - 48.0);
                    let subj = (xf - 48.0).hypot(yf - 40.0) < 26.0 + 3.0 * (5.0 * ang).sin();
                    let base = if subj { [195, 125, 75] } else { [65, 110, 165] };
                    let c = base.map(|v| (v + nv).clamp(0, 255) as u8);
                    let g = ((24.0 - (xf - 51.0).hypot(yf - 38.0)) * 0.6).clamp(-6.0, 6.0);
                    (c, g, (xf - 48.0).hypot(yf - 40.0) <= 5.0, (xf - 12.0).hypot(yf - 12.0) <= 4.0)
                }
                1 => {
                    let nv2 = nv.div_euclid(2);
                    let subj = xf < 64.0 + 8.0 * (yf * 0.12).sin();
                    let base = if subj { [145, 130, 120] } else { [110, 125, 140] };
                    let c = base.map(|v| (v + nv2).clamp(0, 255) as u8);
                    let g = ((60.0 - xf) * 0.4).clamp(-6.0, 6.0);
                    (c, g, (xf - 64.0).hypot(yf - 48.0) <= 5.0, (xf - 68.0).hypot(yf - 24.0) <= 4.0)
                }
                2 => {
                    let subj = (52..59).contains(&x) && (52..59).contains(&y);
                    let base = if subj { [220, 210, 80] } else { [40, 45, 60] };
                    let c = base.map(|v| (v + nv).clamp(0, 255) as u8);
                    let g = ((4.0 - (xf - 55.0).hypot(yf - 55.0)) * 1.5).clamp(-6.0, 6.0);
                    (c, g, x == 55 && y == 55, false)
                }
                3 => {
                    let d = (xf - 30.0).hypot(yf - 25.0);
                    let subj = d < 42.0 && d > 14.0;
                    let c = if subj {
                        [(180 + (x % 40)) as u8, (90 + (y % 50)) as u8, 110]
                    } else {
                        [70, 140, 120].map(|v| (v + nv).clamp(0, 255) as u8)
                    };
                    let g = ((39.0 - d).min(d - 16.0) * 0.5).clamp(-6.0, 6.0);
                    (c, g, (xf - 55.0).hypot(yf - 25.0) <= 4.0, (xf - 30.0).hypot(yf - 25.0) <= 4.0)
                }
                4 => {
                    let subj = ((xf - 540.0) / 260.0).hypot((yf - 36.0) / 22.0) < 1.0 + 0.08 * (xf * 0.03).sin();
                    let base = if subj { [195, 125, 75] } else { [65, 110, 165] };
                    let c = base.map(|v| (v + nv).clamp(0, 255) as u8);
                    let g = ((1.0 - ((xf - 548.0) / 252.0).hypot((yf - 34.0) / 20.0)) * 8.0).clamp(-6.0, 6.0);
                    (c, g, (xf - 540.0).hypot(yf - 36.0) <= 8.0, (xf - 100.0).hypot(yf - 36.0) <= 8.0)
                }
                _ => {
                    let subj = xf > (24.0 + 6.0 * (yf * 0.025).sin()) && (180..960).contains(&y);
                    let base = if subj { [75, 175, 95] } else { [150, 70, 155] };
                    let c = base.map(|v| (v + nv).clamp(0, 255) as u8);
                    let dx = xf - 28.0;
                    let dy = (yf - 186.0).min(952.0 - yf);
                    let g = (dx.min(dy) * 0.4).clamp(-6.0, 6.0);
                    (c, g, (xf - 45.0).hypot(yf - 500.0) <= 6.0, (xf - 10.0).hypot(yf - 500.0) <= 6.0)
                }
            };
            rgb.push(c);
            guess.push(g);
            add.push(a);
            sub.push(s);
        }
    }
    SynthCase { w, h, rgb, guess, add, sub }
}

fn pack_bool_plane(bits: &[bool], w: u32, h: u32) -> Vec<u32> {
    let stride = w.div_ceil(32);
    let mut out = vec![0u32; (stride * h) as usize];
    for y in 0..h {
        for x in 0..w {
            if bits[(y * w + x) as usize] {
                out[(y * stride + x / 32) as usize] |= 1u32 << (x % 32);
            }
        }
    }
    out
}

fn resize_area_f32(src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<f32> {
    let sx = f64::from(sw) / f64::from(dw);
    let sy = f64::from(sh) / f64::from(dh);
    let mut out = vec![0.0f32; (dw * dh) as usize];
    for dy in 0..dh {
        let y0 = f64::from(dy) * sy;
        let y1 = f64::from(dy + 1) * sy;
        let iy0 = y0.floor() as u32;
        let iy1 = (y1.ceil() as u32).min(sh);
        for dx in 0..dw {
            let x0 = f64::from(dx) * sx;
            let x1 = f64::from(dx + 1) * sx;
            let ix0 = x0.floor() as u32;
            let ix1 = (x1.ceil() as u32).min(sw);
            let mut sum = 0.0;
            let mut wt = 0.0;
            for iy in iy0..iy1 {
                let wy = f64::from(iy + 1).min(y1) - f64::from(iy).max(y0);
                for ix in ix0..ix1 {
                    let wx = f64::from(ix + 1).min(x1) - f64::from(ix).max(x0);
                    let w = (wx * wy).max(0.0);
                    sum += f64::from(src[(iy * sw + ix) as usize]) * w;
                    wt += w;
                }
            }
            out[(dy * dw + dx) as usize] = (sum / wt.max(1e-9)) as f32;
        }
    }
    out
}

fn resize_area_rgb(src: &[[u8; 3]], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u32> {
    let sx = f64::from(sw) / f64::from(dw);
    let sy = f64::from(sh) / f64::from(dh);
    let mut out = vec![0u32; (dw * dh) as usize];
    for dy in 0..dh {
        let y0 = f64::from(dy) * sy;
        let y1 = f64::from(dy + 1) * sy;
        let iy0 = y0.floor() as u32;
        let iy1 = (y1.ceil() as u32).min(sh);
        for dx in 0..dw {
            let x0 = f64::from(dx) * sx;
            let x1 = f64::from(dx + 1) * sx;
            let ix0 = x0.floor() as u32;
            let ix1 = (x1.ceil() as u32).min(sw);
            let mut sum = [0.0f64; 3];
            let mut wt = 0.0;
            for iy in iy0..iy1 {
                let wy = f64::from(iy + 1).min(y1) - f64::from(iy).max(y0);
                for ix in ix0..ix1 {
                    let wx = f64::from(ix + 1).min(x1) - f64::from(ix).max(x0);
                    let w = (wx * wy).max(0.0);
                    let c = src[(iy * sw + ix) as usize];
                    for ch in 0..3 {
                        sum[ch] += f64::from(c[ch]) * w;
                    }
                    wt += w;
                }
            }
            let r = (sum[0] / wt.max(1e-9)).round().clamp(0.0, 255.0) as u32;
            let g = (sum[1] / wt.max(1e-9)).round().clamp(0.0, 255.0) as u32;
            let b = (sum[2] / wt.max(1e-9)).round().clamp(0.0, 255.0) as u32;
            out[(dy * dw + dx) as usize] = r | (g << 8) | (b << 16);
        }
    }
    out
}

fn run_edge_case_gpu(r: &mut WgpuRasterizer, snap: &SnapPipelines, case: &SynthCase) -> Vec<bool> {
    let (w, h) = (case.w, case.h);
    let needs_fine = w.max(h) > WORKING_SIDE;
    let [sw, sh] = if needs_fine { small_shape(w, h, WORKING_SIDE) } else { [w, h] };
    let small_rgb_u32 = if needs_fine {
        resize_area_rgb(&case.rgb, w, h, sw, sh)
    } else {
        case.rgb
            .iter()
            .map(|c| u32::from(c[0]) | (u32::from(c[1]) << 8) | (u32::from(c[2]) << 16))
            .collect()
    };
    let small_guess = if needs_fine {
        resize_area_f32(&case.guess, w, h, sw, sh)
    } else {
        case.guess.clone()
    };
    let small_add: Vec<bool> = if needs_fine {
        let f: Vec<f32> = case.add.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect();
        resize_area_f32(&f, w, h, sw, sh).into_iter().map(|v| v > 0.5).collect()
    } else {
        case.add.clone()
    };
    let small_sub: Vec<bool> = if needs_fine {
        let f: Vec<f32> = case.sub.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect();
        resize_area_f32(&f, w, h, sw, sh).into_iter().map(|v| v > 0.5).collect()
    } else {
        case.sub.clone()
    };

    let cert_f32: Vec<u32> = small_guess
        .iter()
        .map(|&g| (0.075 * g.clamp(-6.0, 6.0)).to_bits())
        .collect();
    let chosen_bits: Vec<bool> = small_guess.iter().map(|&g| g > 0.0).collect();
    let s_chosen_u32 = pack_bool_plane(&chosen_bits, sw, sh);
    let mut s_painted_u32 = pack_bool_plane(&small_add, sw, sh);
    s_painted_u32.extend_from_slice(&pack_bool_plane(&small_sub, sw, sh));

    let make_buf = |device: &wgpu::Device, label, words: &[u32]| {
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        })
    };
    let rgb_buf = make_buf(&r.device, "case small rgb", &small_rgb_u32);
    let cert_buf = make_buf(&r.device, "case coarse cert", &cert_f32);
    let chosen_buf = make_buf(&r.device, "case coarse chosen", &s_chosen_u32);
    let painted_buf = make_buf(&r.device, "case coarse painted", &s_painted_u32);

    let reach = (f64::from(sw.max(sh)) / 256.0).round_ties_even() as u32 + 1;
    let mut coarse = EdgeSolve::new(
        &r.device,
        EdgeConfig { origin: [0, 0], w: sw, h: sh, sw, sh, reach, paged_rgb: false, from_coarse: false },
    );
    loop {
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        let done = coarse
            .step(
                r,
                snap,
                &mut enc,
                EdgeInputs {
                    chosen: &chosen_buf,
                    painted: &painted_buf,
                    certainty: &cert_buf,
                    rgb: Some(&rgb_buf),
                    frame: None,
                    scope: None,
                },
            )
            .unwrap();
        r.uploads.finish(&enc);
        enc.submit(&r.queue);
        if done {
            break;
        }
    }

    if !needs_fine {
        extract_hard_mask(r, snap, &coarse, &chosen_buf, w, h)
    } else {
        let s_stride = sw.div_ceil(32);
        let s_plane = s_stride * sh;
        let full_stride = w.div_ceil(32);
        let full_plane = full_stride * h;
        let coarse_line = buffer(&r.device, u64::from(sw * sh) * 4, "case coarse line");
        let fine_chosen = buffer(&r.device, u64::from(full_plane) * 4, "case fine chosen");
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        snap.buf(
            &r.device, &mut enc, "edge_extract_coarse",
            Params { size: [sw, sh, sw.div_ceil(16), s_stride], aux: [s_plane, 0, 0, 0], ..Default::default() },
            [Some(&coarse.tile_map), coarse.pool_a.as_ref(), Some(&coarse_line), Some(&coarse.edge_masks)],
            [sw.div_ceil(8), sh.div_ceil(8)],
        );
        snap.buf(
            &r.device, &mut enc, "upsample_line_chosen",
            Params { size: [sw, sh, w, h], aux: [full_stride, 0, 0, 0], ..Default::default() },
            [Some(&coarse_line), None, Some(&fine_chosen), None],
            [full_stride.div_ceil(8), h.div_ceil(8)],
        );
        enc.submit(&r.queue);

        let mut doc = Document::new(
            PortableId::random(),
            w,
            h,
            DocumentNames { paint: "Art".into(), paper: "Paper".into() },
        );
        let rgb = &case.rgb;
        placement::set_source(
            &mut doc,
            rgba8_source([w, h], |x, y| {
                let c = rgb[(y * w + x) as usize];
                [c[0], c[1], c[2], 255]
            }),
        );
        test_support::submit_settled(r, test_support::packet(doc.scene(), [w, h]));
        let frame = r.artwork_frame.clone().unwrap();

        let mut f_painted_u32 = pack_bool_plane(&case.add, w, h);
        f_painted_u32.extend_from_slice(&pack_bool_plane(&case.sub, w, h));
        let f_painted_buf = make_buf(&r.device, "case fine painted", &f_painted_u32);
        let scale = f64::from(WORKING_SIDE) / f64::from(w.max(h));
        let fine_reach = (1.5 / scale).round_ties_even().max(1.0) as u32;
        let mut fine = EdgeSolve::new(
            &r.device,
            EdgeConfig { origin: [0, 0], w, h, sw, sh, reach: fine_reach, paged_rgb: true, from_coarse: true },
        );
        loop {
            test_support::settle_decodes(r);
            let mut enc = CommandEncoder::new(&r.device, &Default::default());
            match fine.step(
                r,
                snap,
                &mut enc,
                EdgeInputs {
                    chosen: &fine_chosen,
                    painted: &f_painted_buf,
                    certainty: &coarse_line,
                    rgb: None,
                    frame: Some(&frame),
                    scope: Some(&SceneScope::All),
                },
            ) {
                Ok(done) => {
                    r.uploads.finish(&enc);
                    enc.submit(&r.queue);
                    fine.finish_step(r);
                    test_support::complete(r);
                    if done {
                        break;
                    }
                }
                Err(crate::GpuRasterError::NotReady | crate::GpuRasterError::Waiting(_)) => {
                    r.uploads.finish(&enc);
                    enc.submit(&r.queue);
                    test_support::complete(r);
                }
                Err(err) => panic!("fine step failed: {err:?}"),
            }
        }
        extract_hard_mask(r, snap, &fine, &fine_chosen, w, h)
    }
}

#[test]
fn exact_line_matches_python_on_six_stored_cases() {
    assert_eq!(&EDGE_CASES_BIN[0..4], b"SEDC");
    let count = u32::from_le_bytes(EDGE_CASES_BIN[4..8].try_into().unwrap()) as usize;
    assert_eq!(count, 6);

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipes = pipelines(&r.device).clone();
    let snap = pipes.snap(&r.device).clone();
    pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();

    let mut off = 8usize;
    for idx in 0..count {
        let w = u32::from_le_bytes(EDGE_CASES_BIN[off..off + 4].try_into().unwrap());
        let h = u32::from_le_bytes(EDGE_CASES_BIN[off + 4..off + 8].try_into().unwrap());
        let bit_bytes = u32::from_le_bytes(EDGE_CASES_BIN[off + 8..off + 12].try_into().unwrap()) as usize;
        off += 12;
        let ref_res = &EDGE_CASES_BIN[off..off + bit_bytes];
        off += bit_bytes;
        let ref_band = &EDGE_CASES_BIN[off..off + bit_bytes];
        off += bit_bytes;

        let case = make_synth_case(idx);
        assert_eq!((case.w, case.h), (w, h));
        let got = run_edge_case_gpu(&mut r, &snap, &case);

        let mut band_total = 0usize;
        let mut band_diff = 0usize;
        let mut outside_diff = 0usize;
        for i in 0..(w * h) as usize {
            let exp = ((ref_res[i / 8] >> (i % 8)) & 1) != 0;
            let in_band = ((ref_band[i / 8] >> (i % 8)) & 1) != 0;
            if in_band {
                band_total += 1;
                if got[i] != exp {
                    band_diff += 1;
                }
            } else if got[i] != exp {
                outside_diff += 1;
            }
        }
        let pct = 100.0 * band_diff as f64 / band_total.max(1) as f64;
        eprintln!("exact_line case {idx} ({w}x{h}): band_diff={band_diff}/{band_total} ({pct:.3}%), outside_diff={outside_diff}");
        assert_eq!(outside_diff, 0, "case {idx}: pixels outside band differed ({outside_diff})");
        assert!(pct <= 0.5, "case {idx}: band diff {pct:.3}% exceeds 0.5% ({band_diff}/{band_total})");
    }
}

#[test]
fn undecided_area_between_two_sure_ones_settles_without_stripes() {
    let side = 160u32;
    let place = |at: u32| (at % side, at / side);
    let guess = (0..side * side).map(place).map(|(x, y)| match (x, y) {
        (0..12 | 148.., _) => -6.0,
        (_, 0..=62 | 98..) => 6.0,
        _ if x % 3 == 1 && y % 3 == 1 => 2.4,
        _ => -2.4,
    });
    let pixels = (side * side) as usize;
    let case = SynthCase { w: side, h: side, rgb: vec![[150; 3]; pixels], guess: guess.collect(), add: vec![false; pixels], sub: vec![false; pixels] };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let snap = pipelines(&r.device).clone().snap(&r.device).clone();
    pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();
    let selected = run_edge_case_gpu(&mut r, &snap, &case);
    let row = side as usize;
    let alone = (row..pixels - row).filter(|&at| selected[at] != selected[at - row] && selected[at] != selected[at + row]).count();
    assert_eq!(alone, 0, "pixels that differ from both the row above and the row below");
}

#[test]
fn thin_1x4096_picture_exact_line_succeeds() {
    let (w, h) = (1u32, 4096u32);
    assert_eq!(small_shape(w, h, 768), [1, 768]);
    assert_eq!(small_shape(w, h, 192), [1, 192]);
    assert_eq!(small_shape(w, h, 1024), [1, 1024]);
    let mut rgb = Vec::with_capacity(h as usize);
    let mut guess = Vec::with_capacity(h as usize);
    let mut add = Vec::with_capacity(h as usize);
    let sub = vec![false; h as usize];
    for y in 0..h {
        let fg = (1000..3000).contains(&y);
        rgb.push(if fg { [220, 80, 60] } else { [40, 60, 180] });
        let dist = ((y as f32) - 1020.0).min(2980.0 - (y as f32));
        guess.push((dist * 0.2).clamp(-6.0, 6.0));
        add.push((1900..2100).contains(&y));
    }
    let case = SynthCase { w, h, rgb, guess, add, sub };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipes = pipelines(&r.device).clone();
    let snap = pipes.snap(&r.device).clone();
    pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();
    let got = run_edge_case_gpu(&mut r, &snap, &case);
    let selected: usize = got.iter().filter(|&&v| v).count();
    assert!((1800..=2200).contains(&selected), "expected ~2000 selected pixels on 1x4096, got {selected}");
}

#[test]
fn comb_4096_tile_overflow_is_deterministic_and_falls_back_to_coarse_line() {
    let (w, h) = (4096u32, 4096u32);
    let (sw, sh) = (WORKING_SIDE, WORKING_SIDE);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipes = pipelines(&r.device).clone();
    let snap = pipes.snap(&r.device).clone();
    pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();

    let mut doc = Document::new(
        PortableId::random(),
        w,
        h,
        DocumentNames { paint: "Comb".into(), paper: "Paper".into() },
    );
    placement::set_source(
        &mut doc,
        rgba8_source([w, h], |x, y| {
            let tooth = (128..3968).contains(&x) && (128..3968).contains(&y) && ((x / 16) % 2 == 0);
            if tooth { [220, 120, 60, 255] } else { [40, 70, 140, 255] }
        }),
    );
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), [w, h]));
    let frame = r.artwork_frame.clone().unwrap();

    let full_stride = w.div_ceil(32);
    let full_plane = full_stride * h;
    let mut chosen_words = vec![0u32; full_plane as usize];
    for y in 128..3968u32 {
        let row = (y * full_stride) as usize;
        for wx in 4..124usize {
            chosen_words[row + wx] = 0x0000_ffff;
        }
    }
    let coarse_line_f32: Vec<u32> = (0..sw * sh)
        .map(|i| {
            let sx = i % sw;
            let sy = i / sw;
            let on = (32..992).contains(&sx) && (32..992).contains(&sy) && ((sx / 4) % 2 == 0);
            (if on { 1.0f32 } else { 0.0f32 }).to_bits()
        })
        .collect();
    let make_buf = |device: &wgpu::Device, label, words: &[u32]| {
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: &bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        })
    };
    let chosen_buf = make_buf(&r.device, "comb fine chosen", &chosen_words);
    let painted_buf = buffer(&r.device, u64::from(full_plane) * 2 * 4, "comb empty painted");
    let coarse_buf = make_buf(&r.device, "comb coarse line", &coarse_line_f32);

    let run_once = |r: &mut WgpuRasterizer| -> (Vec<bool>, Vec<u32>) {
        let mut fine = EdgeSolve::new(
            &r.device,
            EdgeConfig { origin: [0, 0], w, h, sw, sh, reach: 6, paged_rgb: true, from_coarse: true },
        );
        loop {
            test_support::settle_decodes(r);
            let mut enc = CommandEncoder::new(&r.device, &Default::default());
            match fine.step(
                r,
                &snap,
                &mut enc,
                EdgeInputs {
                    chosen: &chosen_buf,
                    painted: &painted_buf,
                    certainty: &coarse_buf,
                    rgb: None,
                    frame: Some(&frame),
                    scope: Some(&SceneScope::All),
                },
            ) {
                Ok(done) => {
                    r.uploads.finish(&enc);
                    enc.submit(&r.queue);
                    fine.finish_step(r);
                    test_support::complete(r);
                    if done {
                        break;
                    }
                }
                Err(crate::GpuRasterError::NotReady | crate::GpuRasterError::Waiting(_)) => {
                    r.uploads.finish(&enc);
                    enc.submit(&r.queue);
                    test_support::complete(r);
                }
                Err(err) => panic!("comb fine step failed: {err:?}"),
            }
        }
        let wanted = extract_hard_mask(r, &snap, &fine, &chosen_buf, w, h);
        let tiles = readback_u32_range(r, &fine.tile_map, 0, (w.div_ceil(16) * h.div_ceil(16)) as usize);
        (wanted, tiles)
    };

    let (wanted1, tiles1) = run_once(&mut r);
    let (wanted2, tiles2) = run_once(&mut r);
    assert_eq!(tiles1, tiles2, "tile selection beyond 4096 must be deterministic");
    assert_eq!(wanted1, wanted2, "extracted mask beyond 4096 tiles must be deterministic");

    let filled = tiles1.iter().filter(|&&t| t != 0).count();
    assert_eq!(filled, 4096, "comb outline must saturate the 4096-tile cap");
    let tiles_w = w.div_ceil(16);
    let mut dropped_band_pixels = 0usize;
    for y in 128..3968u32 {
        let ty = y / 16;
        let row = (y * full_stride) as usize;
        for tx in 8..248u32 {
            if tiles1[(ty * tiles_w + tx) as usize] != 0 {
                continue;
            }
            for lx in 0..16u32 {
                let x = tx * 16 + lx;
                let expected = ((chosen_words[row + (x / 32) as usize] >> (x % 32)) & 1) != 0;
                assert_eq!(
                    wanted1[(y * w + x) as usize],
                    expected,
                    "unslotted tile ({tx},{ty}) at ({x},{y}) must equal enlarged coarse line"
                );
            }
            dropped_band_pixels += 16;
        }
    }
    assert!(dropped_band_pixels > 100_000, "comb must leave overflowed band tiles for fallback check");
}

fn shipped_weights_bytes() -> Arc<[u8]> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/selection.bin");
    std::fs::read(&path)
        .unwrap_or_else(|err| panic!("missing shipped selection weights at {}: {err}", path.display()))
        .into()
}

#[test]
fn snap_availability_and_shader_loading_progress_and_permanent_failure() {
    let extent = [64, 64];
    let document = placement::paint_document(extent, "Snap look");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert!(r.snap_selection_available(extent));
    assert!(!r.object_weights_loaded());

    let budget = r.factory.memory_budget().clone();
    let drain = budget.admit_import(budget.import_headroom_bytes().saturating_sub(1024 * 1024)).unwrap();
    assert!(r.snap_selection_available(extent));
    drop(drain);

    assert!(r.load_object_weights(Arc::from(&b"not a network"[..])).is_err());
    assert!(!r.object_weights_loaded());

    r.load_object_weights(shipped_weights_bytes()).unwrap();
    assert!(r.object_weights_loaded());
    assert!(r.snap_selection_available(extent));
    test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
    assert_eq!(r.snap_loading_progress(), None);

    let source = RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All };
    let req = LookRequest {
        id: 1,
        stroke: 1,
        source: source.clone(),
        region: [0, 0, 64, 64],
        side: 256,
        points: Arc::from([SnapPoint { x: 32.0, y: 32.0, adding: true }]),
        marks: Arc::from([]),
        previous: None,
    };
    let held = r.compilation.batch();
    r.prepare_look(Some(&req));
    r.step_object_prefetch().unwrap();
    assert!(r.snap_loading_progress().is_some_and(|(done, total)| done < total));
    drop(held);
    let look = test_support::wait_until("cold look finishes", || {
        r.step_object_prefetch().unwrap();
        r.compilation.drive();
        test_support::complete(&r);
        r.take_look().ok_or(())
    });
    assert!(look.guesses.is_some());
    assert_eq!(r.snap_loading_progress(), None);

    let mut r_fail = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r_fail.load_object_weights(shipped_weights_bytes()).unwrap();
    test_support::submit_settled(&mut r_fail, test_support::packet(document.scene(), extent));
    pipelines(&r_fail.device).snap(&r_fail.device).all().first().unwrap().fail("refused by the driver");
    r_fail.prepare_look(Some(&LookRequest { id: 2, ..req }));
    let refused = test_support::wait_until("failed shader refuses look", || {
        r_fail.step_object_prefetch().unwrap();
        r_fail.compilation.drive();
        r_fail.take_look().ok_or(())
    });
    assert!(refused.guesses.is_none());
    let _ = r_fail.refuse_failed_object_network();
    assert!(!r_fail.snap_selection_available(extent));
}

#[test]
fn edge_settle_rgb_passes_only_capture_outline_band_pages() {
    let extent = [2048u32, 2048];
    let mut doc = Document::new(
        PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Ring".into(), paper: "Paper".into() },
    );
    placement::set_source(
        &mut doc,
        rgba8_source(extent, |x, y| {
            if (x as f32 - 1024.0).hypot(y as f32 - 1024.0) <= 140.0 {
                [230, 80, 60, 255]
            } else {
                [35, 55, 95, 255]
            }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let snap = pipelines(&r.device).snap(&r.device).clone();
    pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));

    let side = 384u32;
    let [gw, gh] = layer_render::small_shape(extent[0], extent[1], side / 4);
    let mut cells = vec![0.0f32; (gw * gh) as usize];
    let mut marks = vec![0u8; (gw * gh) as usize];
    for cy in 0..gh {
        let py = (cy as f32 + 0.5) * (extent[1] as f32 / gh as f32);
        for cx in 0..gw {
            let px = (cx as f32 + 0.5) * (extent[0] as f32 / gw as f32);
            let d = 148.0 - (px - 1024.0).hypot(py - 1024.0);
            cells[(cy * gw + cx) as usize] = (d * 0.25).clamp(-6.0, 6.0);
            if (px - 1024.0).hypot(py - 1024.0) <= 40.0 {
                marks[(cy * gw + cx) as usize] = 1;
            }
        }
    }
    let area = layer_render::PaintArea {
        region: [0, 0, extent[0], extent[1]],
        side,
        cells: Arc::from(cells),
        settle: None,
    };
    let settle_cfg = layer_render::PaintSettle {
        source: RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
        marks: Arc::from(marks),
        antialias: true,
    };

    let passes_before = r.metrics.command_passes;
    let mut job = super::snap::AreaSettle::new(&mut r, 1, &area, &settle_cfg).unwrap();
    let mut steps = 0usize;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let settled = loop {
        test_support::settle_decodes(&mut r);
        if let Some((buf, _)) = job.step(&mut r).unwrap() {
            break buf;
        }
        steps += 1;
        test_support::complete(&r);
        assert!(std::time::Instant::now() < deadline, "edge settle timed out");
    };
    let passes = r.metrics.command_passes - passes_before;
    eprintln!("2048x2048 compact disc settle: steps={steps}, command_passes={passes}");
    assert!(passes < 420, "expected outline-band-only RGB passes (<420 total incl. 320 edge iter passes), got {passes} over {steps} steps");
    assert!(steps < 30, "expected fewer than 30 steps for compact outline in 2048x2048, got {steps}");
    let stride4 = extent[0].div_ceil(4);
    let words = readback_u32_range(&r, &settled, 8, (stride4 * extent[1]) as usize);
    let at = |x: u32, y: u32| ((words[(y * stride4 + x / 4) as usize] >> ((x % 4) * 8)) & 255) as u8;
    assert_eq!(at(1024, 1024), 255);
    assert_eq!(at(1024 + 146, 1024), 0);
    assert_eq!(at(100, 100), 0);
}

#[test]
fn edge_settle_simultaneous_gpu_storage_stays_within_reservation() {
    for extent in [[2048u32, 2048], [2048, 32]] {
        let mut doc = Document::new(
            PortableId::random(),
            extent[0],
            extent[1],
            DocumentNames { paint: "Overlap".into(), paper: "Paper".into() },
        );
        let cx0 = extent[0] as f32 * 0.5;
        let cy0 = extent[1] as f32 * 0.5;
        let rad = (extent[0].min(extent[1]) as f32 * 0.35).max(8.0);
        placement::set_source(
            &mut doc,
            rgba8_source(extent, |x, y| {
                if (x as f32 - cx0).hypot(y as f32 - cy0) <= rad {
                    [225, 70, 55, 255]
                } else {
                    [40, 60, 100, 255]
                }
            }),
        );
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let snap = pipelines(&r.device).snap(&r.device).clone();
        pollster::block_on(r.compilation.prepare_all(snap.all().iter())).unwrap();
        test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));

        let side = 384u32;
        let [gw, gh] = layer_render::small_shape(extent[0], extent[1], side / 4);
        let mut cells = vec![0.0f32; (gw * gh) as usize];
        let mut marks = vec![0u8; (gw * gh) as usize];
        for cy in 0..gh {
            let py = (cy as f32 + 0.5) * (extent[1] as f32 / gh as f32);
            for cx in 0..gw {
                let px = (cx as f32 + 0.5) * (extent[0] as f32 / gw as f32);
                let d = (rad + 6.0) - (px - cx0).hypot(py - cy0);
                cells[(cy * gw + cx) as usize] = (d * 0.25).clamp(-6.0, 6.0);
                if (px - cx0).hypot(py - cy0) <= rad * 0.3 {
                    marks[(cy * gw + cx) as usize] = 1;
                }
            }
        }
        let area = layer_render::PaintArea {
            region: [0, 0, extent[0], extent[1]],
            side,
            cells: Arc::from(cells),
            settle: None,
        };
        let settle_cfg = layer_render::PaintSettle {
            source: RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
            marks: Arc::from(marks),
            antialias: true,
        };
        let capture_page = crate::texture_bytes_for(
            wgpu::Extent3d { width: crate::PAGE_SIZE, height: crate::PAGE_SIZE, depth_or_array_layers: 1 },
            1,
            wgpu::TextureDimension::D2,
            r.device.working_format(),
        );
        let mut job = super::snap::AreaSettle::new(&mut r, 1, &area, &settle_cfg).unwrap();
        let reserved = job.reserved_bytes();
        if extent == [2048, 2048] {
            assert!(reserved < 75 << 20, "2048x2048 reservation should reuse/free coarse pool instead of inflating: {reserved}");
        }
        let mut peak_simultaneous = 0u64;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut step_num = 0usize;
        loop {
            test_support::settle_decodes(&mut r);
            let prev_bufs = job.live_buffers();
            let prev_capture = job.uses_capture_page();
            let res = job.step(&mut r).unwrap();
            let mut union = prev_bufs;
            for b in job.live_buffers() {
                if !union.iter().any(|old| old == &b) {
                    union.push(b);
                }
            }
            if let Some((ref settled, _)) = res && !union.iter().any(|old| old == settled) {
                union.push(settled.clone());
            }
            let cap = if prev_capture || job.uses_capture_page() { capture_page } else { 0 };
            let simultaneous = union.iter().map(wgpu::Buffer::size).sum::<u64>() + cap;
            peak_simultaneous = peak_simultaneous.max(simultaneous);
            assert!(
                simultaneous <= reserved,
                "{extent:?} step {step_num}: simultaneous GPU storage {simultaneous} exceeds reservation {reserved}"
            );
            if res.is_some() {
                break;
            }
            step_num += 1;
            test_support::complete(&r);
            assert!(std::time::Instant::now() < deadline, "edge settle timed out");
        }
        eprintln!("{extent:?} settle: reserved={reserved}, peak_simultaneous={peak_simultaneous}");
    }
}

#[test]
fn edge_settle_reservation_held_through_escape_and_final_consumer_until_gpu_retirement() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let extent = [256u32, 256];
    let mut doc = Document::new(
        PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Lifetime".into(), paper: "Paper".into() },
    );
    placement::set_source(
        &mut doc,
        rgba8_source(extent, |x, y| {
            if (x as f32 - 128.0).hypot(y as f32 - 128.0) <= 60.0 {
                [230, 80, 60, 255]
            } else {
                [35, 55, 95, 255]
            }
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert_ne!(r.adapter.get_info().device_type, wgpu::DeviceType::Cpu);
    let snap = pipelines(&r.device).snap(&r.device).clone();
    pollster::block_on(
        r.compilation.prepare_all(
            snap.all()
                .iter()
                .chain(r.recipes.selection_paint.pipelines.iter())
                .chain(r.selection_clip.pipelines()),
        ),
    )
    .unwrap();
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));
    let (busy_cancel, mut busy_finish) = {
        let (_, _, f) = test_support::bounded_outstanding_gpu_work(&r);
        (f(1), Some(f(1)))
    };

    let [gw, gh] = layer_render::small_shape(extent[0], extent[1], 64);
    let mut cells = vec![0.0f32; (gw * gh) as usize];
    let mut marks = vec![0u8; (gw * gh) as usize];
    for cy in 0..gh {
        let py = (cy as f32 + 0.5) * (extent[1] as f32 / gh as f32);
        for cx in 0..gw {
            let px = (cx as f32 + 0.5) * (extent[0] as f32 / gw as f32);
            cells[(cy * gw + cx) as usize] = ((64.0 - (px - 128.0).hypot(py - 128.0)) * 0.25).clamp(-6.0, 6.0);
            if (px - 128.0).hypot(py - 128.0) <= 20.0 {
                marks[(cy * gw + cx) as usize] = 1;
            }
        }
    }
    let make_req = |id: u64| layer_render::SelectionPaint {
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
            region: [0, 0, extent[0], extent[1]],
            side: 256,
            cells: Arc::from(cells.clone()),
            settle: Some(layer_render::PaintSettle {
                source: RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
                marks: Arc::from(marks.clone()),
                antialias: true,
            }),
        })),
        finish: true,
        restart: false,
    };

    let budget = r.factory.memory_budget().clone();
    let headroom_before = budget.import_headroom_bytes();

    let req_cancel = make_req(901);
    r.queue.submit([busy_cancel]);
    assert!(!r.paint_selection(&req_cancel).unwrap());
    let expected_reserved = r.selection_painter.as_ref().unwrap().active.as_ref().unwrap().settle_reserved_bytes().unwrap();
    assert!(expected_reserved > 0);
    let done_cancel = Arc::new(AtomicBool::new(false));
    let done_cancel_cb = done_cancel.clone();
    r.queue.on_submitted_work_done(move || done_cancel_cb.store(true, Ordering::Release));
    r.cancel_selection_paint();
    let still_in_flight = !done_cancel.load(Ordering::Acquire);
    let headroom_after_cancel = budget.import_headroom_bytes();
    assert!(still_in_flight, "GPU work finished before cancel headroom check");
    assert!(
        headroom_after_cancel <= headroom_before - expected_reserved,
        "cancel dropped edge reservation while GPU work was still in flight: before={headroom_before}, after={headroom_after_cancel}, expected_reserved={expected_reserved}"
    );
    test_support::complete(&r);
    r.device.retirement_handle().flush().unwrap();
    assert_eq!(budget.import_headroom_bytes(), headroom_before, "headroom must return completely after cancel retirement");

    let req_finish = make_req(902);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let on_last = r.selection_painter.as_ref().and_then(|p| p.active.as_ref()).is_some_and(|a| a.settle_on_last_chunk());
        if on_last && let Some(cmd) = busy_finish.take() {
            r.queue.submit([cmd]);
        }
        let finished = r.paint_selection(&req_finish).unwrap();
        if finished {
            let done_finish = Arc::new(AtomicBool::new(false));
            let done_finish_cb = done_finish.clone();
            r.queue.on_submitted_work_done(move || done_finish_cb.store(true, Ordering::Release));
            let still_in_flight = !done_finish.load(Ordering::Acquire);
            let headroom_after_finish = budget.import_headroom_bytes();
            assert!(still_in_flight, "GPU work finished before final consumer headroom check");
            assert!(
                headroom_after_finish <= headroom_before - expected_reserved,
                "final consumer dropped edge reservation while GPU still read settled buffer: before={headroom_before}, after={headroom_after_finish}, expected_reserved={expected_reserved}"
            );
            break;
        }
        test_support::complete(&r);
        assert!(std::time::Instant::now() < deadline, "finish settle timed out");
    }
    let _ = test_support::wait_until("selection capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    test_support::complete(&r);
    r.device.retirement_handle().flush().unwrap();
    assert_eq!(budget.import_headroom_bytes(), headroom_before, "headroom must return completely after final consumer retirement");
}
