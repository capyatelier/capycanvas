use super::snap::{Dispatch, DispatchGrid, EdgeConfig, EdgeInputs, EdgeSolve, SnapPipelines};
use super::steps::pipelines;
use super::weights::small_shape;
use crate::{
    WgpuRasterizer,
    analysis_compute::{Params, buffer},
    compile::tests::{ordered_demands, queued_recipes, requested},
    layer_tests::placement,
    submission::CommandEncoder,
    test_support,
};
use layer_core::{
    Document, DocumentNames, Point, Selection, SelectionPixels,
    authored::{PortableId, SceneScope},
    color::source::rgba8_source,
};
use layer_render::{
    CanvasRenderer, RegionOutput, RegionSource, RegionTask, SnapPoint, SnapSelectionRequest,
    SnapStroke,
};
use std::sync::Arc;
use wgpu::util::DeviceExt;

const EDGE_CASES_BIN: &[u8] = include_bytes!("../fixtures/snap_edge_cases.bin");
const SYNTH_STROKES_BIN: &[u8] = include_bytes!("../fixtures/snap_synth_strokes.bin");
const WORKING_SIDE: u32 = 1024;

fn readback_u32_range(r: &WgpuRasterizer, src: &wgpu::Buffer, offset_words: u64, count: usize) -> Vec<u32> {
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
        EdgeConfig { w: sw, h: sh, sw, sh, reach, is_fine: false },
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

    let final_masks = if !needs_fine {
        let stride = w.div_ceil(32);
        let plane = stride * h;
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        snap.dispatch(&r.device, &mut enc, Dispatch {
            entry: "edge_extract_wanted",
            params: Params { size: [w, h, w.div_ceil(16), stride], aux: [plane, 0, 0, 0], ..Default::default() },
            in0: Some(&coarse.tile_map),
            in1: Some(&coarse.pool_a),
            out0: Some(&coarse.edge_masks),
            out1: Some(&chosen_buf),
            texture: None,
            grid: DispatchGrid::Direct([stride.div_ceil(8), h.div_ceil(8)]),
        });
        enc.submit(&r.queue);
        readback_u32_range(r, &coarse.edge_masks, u64::from(plane) * 2, plane as usize)
    } else {
        let s_stride = sw.div_ceil(32);
        let s_plane = s_stride * sh;
        let full_stride = w.div_ceil(32);
        let full_plane = full_stride * h;
        let coarse_line = buffer(&r.device, u64::from(sw * sh) * 4, "case coarse line");
        let fine_chosen = buffer(&r.device, u64::from(full_plane) * 4, "case fine chosen");
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        snap.dispatch(&r.device, &mut enc, Dispatch {
            entry: "edge_extract_coarse",
            params: Params { size: [sw, sh, sw.div_ceil(16), s_stride], aux: [s_plane, 0, 0, 0], ..Default::default() },
            in0: Some(&coarse.tile_map),
            in1: Some(&coarse.pool_a),
            out0: Some(&coarse_line),
            out1: Some(&coarse.edge_masks),
            texture: None,
            grid: DispatchGrid::Direct([sw.div_ceil(8), sh.div_ceil(8)]),
        });
        snap.dispatch(&r.device, &mut enc, Dispatch {
            entry: "upsample_line_chosen",
            params: Params { size: [sw, sh, w, h], aux: [full_stride, 0, 0, 0], ..Default::default() },
            in0: Some(&coarse_line),
            in1: None,
            out0: Some(&fine_chosen),
            out1: None,
            texture: None,
            grid: DispatchGrid::Direct([full_stride.div_ceil(8), h.div_ceil(8)]),
        });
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
            EdgeConfig { w, h, sw, sh, reach: fine_reach, is_fine: true },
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
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        snap.dispatch(&r.device, &mut enc, Dispatch {
            entry: "edge_extract_wanted",
            params: Params { size: [w, h, w.div_ceil(16), full_stride], aux: [full_plane, 0, 0, 0], ..Default::default() },
            in0: Some(&fine.tile_map),
            in1: Some(&fine.pool_a),
            out0: Some(&fine.edge_masks),
            out1: Some(&fine_chosen),
            texture: None,
            grid: DispatchGrid::Direct([full_stride.div_ceil(8), h.div_ceil(8)]),
        });
        enc.submit(&r.queue);
        readback_u32_range(r, &fine.edge_masks, u64::from(full_plane) * 2, full_plane as usize)
    };

    let stride = w.div_ceil(32);
    let mut out = vec![false; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let word = final_masks[(y * stride + x / 32) as usize];
            out[(y * w + x) as usize] = ((word >> (x % 32)) & 1) != 0;
        }
    }
    out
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

fn selection_from_u8_mask(w: u32, h: u32, mask: &[u8]) -> Arc<Selection> {
    let stride = w.div_ceil(4);
    let mut words = vec![0u32; (stride * h) as usize];
    let mut bounds = [w, h, 0u32, 0u32];
    for y in 0..h {
        for x in 0..w {
            if mask[(y * w + x) as usize] != 0 {
                words[(y * stride + x / 4) as usize] |= 255u32 << ((x % 4) * 8);
                bounds[0] = bounds[0].min(x);
                bounds[1] = bounds[1].min(y);
                bounds[2] = bounds[2].max(x + 1);
                bounds[3] = bounds[3].max(y + 1);
            }
        }
    }
    let pixels = Arc::new(SelectionPixels::bytes([w, h], bounds, words).unwrap());
    Arc::new(Selection::pixels(pixels))
}

fn points_along_path(path: &[[f32; 2]], radius: f32, max_side: u32, adding: bool) -> Vec<SnapPoint> {
    if path.len() == 1 {
        return vec![SnapPoint { x: path[0][0], y: path[0][1], adding }];
    }
    let mut lengths = vec![0.0f32; path.len()];
    for i in 1..path.len() {
        let dx = path[i][0] - path[i - 1][0];
        let dy = path[i][1] - path[i - 1][1];
        lengths[i] = lengths[i - 1] + dx.hypot(dy);
    }
    let total = *lengths.last().unwrap();
    let step = (radius * 1.5).max(max_side as f32 / 20.0);
    let count = ((total / step).round_ties_even() as i32 + 1).clamp(2, 5) as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let target = (i as f32 + 0.5) / count as f32 * total;
        let seg = lengths
            .windows(2)
            .position(|w| target <= w[1])
            .unwrap_or(path.len() - 2);
        let span = lengths[seg + 1] - lengths[seg];
        let t = if span > 0.0 { (target - lengths[seg]) / span } else { 0.0 };
        out.push(SnapPoint {
            x: path[seg][0] + (path[seg + 1][0] - path[seg][0]) * t,
            y: path[seg][1] + (path[seg + 1][1] - path[seg][1]) * t,
            adding,
        });
    }
    out
}

fn run_snap_task_measuring_peak(r: &mut WgpuRasterizer, req: SnapSelectionRequest) -> (Arc<Selection>, u64) {
    assert!(r.request_region(RegionTask::Snap(Box::new(req))).unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let weights_bytes = r.factory.object_weights().map_or(0, |w| w.buffer_bytes());
    let mut peak = 0u64;
    loop {
        let cur = weights_bytes
            + r.object_reading_storage_bytes()
            + r.regions.as_ref().map_or(0, |reg| reg.storage_bytes());
        peak = peak.max(cur);
        if let Some(res) = r.take_region() {
            let RegionOutput::Mask(mask) = res.unwrap() else {
                panic!("expected mask output");
            };
            return (Arc::new(Selection::pixels(mask.pixels)), peak);
        }
        test_support::complete(r);
        assert!(std::time::Instant::now() < deadline, "snap task timed out");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn shipped_weights_bytes() -> Arc<[u8]> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/selection.bin");
    std::fs::read(&path)
        .unwrap_or_else(|err| panic!("missing shipped selection weights at {}: {err}", path.display()))
        .into()
}

fn unpack_bit_mask(bytes: &[u8], count: usize) -> Vec<u8> {
    (0..count).map(|i| u8::from(((bytes[i / 8] >> (i % 8)) & 1) != 0)).collect()
}

#[test]
fn synthetic_whole_stroke_matches_painted_selection_and_fits_working_bytes() {
    assert_eq!(&SYNTH_STROKES_BIN[..4], b"SSS1");
    let u32_at = |o: usize| u32::from_le_bytes(SYNTH_STROKES_BIN[o..o + 4].try_into().unwrap());
    let f32_at = |o: usize| f32::from_le_bytes(SYNTH_STROKES_BIN[o..o + 4].try_into().unwrap());
    let (w, h, count) = (u32_at(4), u32_at(8), u32_at(12) as usize);
    assert_eq!((w, h, count), (256, 192, 3));
    let mut off = 16usize;
    let mut spec = Vec::with_capacity(count);
    for _ in 0..count {
        let n_pts = u32_at(off) as usize;
        let radius = f32_at(off + 4);
        let adding = u32_at(off + 8) != 0;
        off += 12;
        let mut path = Vec::with_capacity(n_pts);
        for _ in 0..n_pts {
            path.push([f32_at(off), f32_at(off + 4)]);
            off += 8;
        }
        spec.push((path, radius, adding));
    }
    let pix = (w * h) as usize;
    let bit_bytes = pix.div_ceil(8);
    let mut refs = Vec::with_capacity(count);
    for _ in 0..count {
        let area = unpack_bit_mask(&SYNTH_STROKES_BIN[off..off + bit_bytes], pix);
        off += bit_bytes;
        let cov = unpack_bit_mask(&SYNTH_STROKES_BIN[off..off + bit_bytes], pix);
        off += bit_bytes;
        refs.push((area, cov));
    }
    assert_eq!(off, SYNTH_STROKES_BIN.len());

    let mut doc = Document::new(
        PortableId::random(),
        w,
        h,
        DocumentNames { paint: "Art".into(), paper: "Paper".into() },
    );
    placement::set_source(
        &mut doc,
        rgba8_source([w, h], |x, y| {
            let nv = noise_val(x, y, 7);
            let (dx_a, dy_a) = (x as f32 - 86.0, y as f32 - 96.0);
            let (dx_b, dy_b) = (x as f32 - 170.0, y as f32 - 96.0);
            let base = if dx_b * dx_b + dy_b * dy_b <= 44.0 * 44.0 {
                [235i32, 205, 95]
            } else if dx_a * dx_a + dy_a * dy_a <= 50.0 * 50.0 {
                [215, 110, 62]
            } else {
                [36 + (x * 24 / w) as i32, 56 + (y * 24 / h) as i32, 92 + (x * 20 / w) as i32]
            };
            [
                (base[0] + nv).clamp(0, 255) as u8,
                (base[1] + nv).clamp(0, 255) as u8,
                (base[2] + nv).clamp(0, 255) as u8,
                255,
            ]
        }),
    );
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(shipped_weights_bytes()).unwrap();
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), [w, h]));

    let source = RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let mut strokes: Vec<SnapStroke> = Vec::new();
    let mut points: Vec<SnapPoint> = Vec::new();
    let mut prev: Option<Arc<Selection>> = None;
    let estimated_working = r.factory.snap_working_bytes([w, h]);
    let mut max_peak = 0u64;

    for (idx, ((path, radius, adding), (area_ref, cov_ref))) in spec.iter().zip(refs.iter()).enumerate() {
        let fp = selection_from_u8_mask(w, h, area_ref);
        points.retain(|p| {
            p.adding == *adding
                || fp.coverage_at(Point {
                    x: p.x.round().clamp(0.0, (w - 1) as f32) + 0.5,
                    y: p.y.round().clamp(0.0, (h - 1) as f32) + 0.5,
                }) <= 0.5
        });
        points.extend(points_along_path(path, *radius, w.max(h), *adding));
        if points.len() > 24 {
            let drop_n = points.len() - 24;
            points.drain(..drop_n);
        }
        strokes.push(SnapStroke { footprint: fp, adding: *adding });
        let (sel, peak) = run_snap_task_measuring_peak(
            &mut r,
            SnapSelectionRequest {
                request_id: (idx + 1) as u64,
                source: source.clone(),
                strokes: Arc::from(strokes.as_slice()),
                points: Arc::from(points.as_slice()),
                previous: prev.clone(),
                antialias: true,
            },
        );
        max_peak = max_peak.max(peak);
        let (mut inter, mut union, mut only_gpu, mut only_ref) = (0usize, 0usize, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                let p = Point { x: x as f32 + 0.5, y: y as f32 + 0.5 };
                let g = sel.coverage_at(p) > 0.5;
                let e = cov_ref[(y * w + x) as usize] != 0;
                if g && e { inter += 1; }
                if g || e { union += 1; }
                if g && !e { only_gpu += 1; }
                if e && !g { only_ref += 1; }
                if let Some(prev_sel) = &prev {
                    let c0 = prev_sel.coverage_at(p);
                    let c1 = sel.coverage_at(p);
                    if *adding {
                        assert!(c1 + 1e-4 >= c0, "stroke {} (add) removed coverage at ({x},{y}): {c0} -> {c1}", idx + 1);
                    } else {
                        assert!(c1 <= c0 + 1e-4, "stroke {} (sub) added coverage at ({x},{y}): {c0} -> {c1}", idx + 1);
                    }
                }
            }
        }
        let iou = inter as f64 / union.max(1) as f64;
        eprintln!(
            "synth stroke {} ({}): iou={iou:.5} only_gpu={only_gpu} only_ref={only_ref}",
            idx + 1,
            if *adding { "Add" } else { "Subtract" },
        );
        assert!(iou >= 0.99, "synth stroke {} overlap {iou:.5} < 0.99", idx + 1);
        prev = Some(sel);
    }

    assert!(
        max_peak > 0 && max_peak <= estimated_working,
        "observed peak {max_peak} must be within snap_working_bytes {estimated_working}"
    );
    assert!(
        estimated_working <= max_peak * 2 + (8 << 20),
        "snap_working_bytes {estimated_working} overshoots observed peak {max_peak} by too much"
    );

    let mut soft_words = vec![0u32; (w.div_ceil(4) * h) as usize];
    for y in 8..36u32 {
        for x in 204..244u32 {
            let v = (((x - 204) + (y - 8)) * 255 / 68).min(255);
            soft_words[(y * w.div_ceil(4) + x / 4) as usize] |= v << ((x % 4) * 8);
        }
    }
    let soft_prev = Arc::new(Selection::pixels(Arc::new(
        SelectionPixels::bytes([w, h], [204, 8, 244, 36], soft_words).unwrap(),
    )));
    let fp1 = selection_from_u8_mask(w, h, &refs[0].0);
    let (sel_soft, _) = run_snap_task_measuring_peak(
        &mut r,
        SnapSelectionRequest {
            request_id: (count + 1) as u64,
            source,
            strokes: Arc::from([SnapStroke { footprint: fp1, adding: true }]),
            points: Arc::from(points_along_path(&spec[0].0, spec[0].1, w.max(h), true)),
            previous: Some(soft_prev.clone()),
            antialias: true,
        },
    );
    for y in 8..36u32 {
        for x in 204..244u32 {
            let p = Point { x: x as f32 + 0.5, y: y as f32 + 0.5 };
            assert_eq!(
                (sel_soft.coverage_at(p) * 255.0).round() as u8,
                (soft_prev.coverage_at(p) * 255.0).round() as u8,
                "soft selection elsewhere altered at ({x},{y})"
            );
        }
    }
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

    let run_once = |r: &mut WgpuRasterizer| -> (Vec<u32>, Vec<u32>) {
        let mut fine = EdgeSolve::new(
            &r.device,
            EdgeConfig { w, h, sw, sh, reach: 6, is_fine: true },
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
        let mut enc = CommandEncoder::new(&r.device, &Default::default());
        snap.dispatch(&r.device, &mut enc, Dispatch {
            entry: "edge_extract_wanted",
            params: Params { size: [w, h, w.div_ceil(16), full_stride], aux: [full_plane, 0, 0, 0], ..Default::default() },
            in0: Some(&fine.tile_map),
            in1: Some(&fine.pool_a),
            out0: Some(&fine.edge_masks),
            out1: Some(&chosen_buf),
            texture: None,
            grid: DispatchGrid::Direct([full_stride.div_ceil(8), h.div_ceil(8)]),
        });
        enc.submit(&r.queue);
        let wanted = readback_u32_range(r, &fine.edge_masks, u64::from(full_plane) * 2, full_plane as usize);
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
            let wx = (tx / 2) as usize;
            let shift = (tx % 2) * 16;
            let mask16 = 0xffffu32 << shift;
            assert_eq!(
                wanted1[row + wx] & mask16,
                chosen_words[row + wx] & mask16,
                "unslotted tile ({tx},{ty}) at y={y} must equal enlarged coarse line"
            );
            dropped_band_pixels += 16;
        }
    }
    assert!(dropped_band_pixels > 100_000, "comb must leave overflowed band tiles for fallback check");
}

fn snap_stroke(document: &Document, previous: Option<Arc<Selection>>) -> RegionTask {
    RegionTask::Snap(Box::new(SnapSelectionRequest {
        request_id: 1,
        source: RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All },
        strokes: Arc::from([SnapStroke { footprint: selection_from_u8_mask(64, 64, &[1; 64 * 64]), adding: true }]),
        points: Arc::from([SnapPoint { x: 32., y: 32., adding: true }]),
        previous,
        antialias: true,
    }))
}

#[test]
fn choosing_snap_prepares_every_shader_a_stroke_uses() {
    let extent = [64, 64];
    let document = placement::paint_document(extent, "Prepared Snap");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(shipped_weights_bytes()).unwrap();
    r.prepare_object_reading(Some(&RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All }));
    test_support::wait_until("Snap's shaders are prepared", || {
        test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
        let ready = r.regions.as_ref().and_then(|regions| regions.snap_recipes.as_ref()).is_some_and(|recipes| recipes.ready());
        (ready && r.object_reading_info().is_some_and(|reading| reading.completed_passes == reading.encoder_passes)).then_some(()).ok_or(())
    });
    for previous in [None, Some(selection_from_u8_mask(64, 64, &[1; 64 * 64]))] {
        assert!(r.request_region(snap_stroke(&document, previous)).unwrap());
        test_support::wait_until("a stroke finishes", || {
            test_support::complete(&r);
            let region = r.take_region();
            assert_eq!(queued_recipes(&r.compilation), 0, "a stroke after preparation builds no shader");
            assert_eq!(r.snap_loading_progress(), None);
            region.ok_or(())
        }).unwrap();
    }
}

#[test]
fn the_marks_of_a_stroke_are_prepared_before_the_rest_of_snap() {
    let extent = [64, 64];
    let document = placement::paint_document(extent, "Snap marks first");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(shipped_weights_bytes()).unwrap();
    test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
    assert_eq!(r.snap_loading_progress(), None);
    let mut marks = crate::compile::Needs::default();
    marks.selection_paint(&r);
    let marks: Vec<_> = marks.compute.iter().filter(|recipe| !recipe.ready()).map(|recipe| recipe.identity()).collect();
    assert!(!marks.is_empty());
    let _held = r.compilation.batch();
    r.prepare_snap().unwrap();
    let queued = ordered_demands(&r.compilation, crate::startup::OTHER);
    assert!(queued.len() > marks.len());
    assert_eq!(queued[..marks.len()], marks);
    let counted = r.snap_loading_progress();
    assert!(counted.is_some_and(|(done, total)| done < total));
    assert!(r.request_region(snap_stroke(&document, None)).unwrap());
    assert_eq!(r.snap_loading_progress(), counted, "a stroke's request keeps the count");
}

#[test]
fn a_stroke_before_preparation_requests_every_shader_at_once_and_counts_them() {
    let extent = [64, 64];
    let document = placement::paint_document(extent, "Unprepared Snap");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.load_object_weights(shipped_weights_bytes()).unwrap();
    test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
    assert_eq!(r.snap_loading_progress(), None);
    assert!(r.request_region(snap_stroke(&document, None)).unwrap());
    assert!(r.take_region().is_none());
    let recipes = r.regions.as_ref().unwrap().snap_recipes.clone().unwrap();
    assert!(recipes.compute.iter().all(|recipe| recipe.ready() || requested(&r.compilation, recipe, crate::startup::BRUSH)));
    let mut counts = vec![r.snap_loading_progress().expect("the first stroke waits for its shaders")];
    let mut after_shaders = 0;
    test_support::wait_until("the first stroke finishes", || {
        test_support::complete(&r);
        if let Some(region) = r.take_region() { return Ok(region); }
        after_shaders += usize::from(recipes.ready());
        counts.push(r.snap_loading_progress().expect("the first stroke counts until its outline arrives"));
        Err(())
    }).unwrap();
    assert!(after_shaders > 1);
    assert!(counts.is_sorted() && counts.iter().all(|(done, total)| done < total), "{counts:?}");
    assert_eq!(r.snap_loading_progress(), None);
}

#[test]
fn a_network_shader_that_fails_for_good_ends_the_stroke_and_refuses_snap() {
    let extent = [64, 64];
    let document = placement::paint_document(extent, "Failing network");
    let source = RegionSource::Scene { snapshot: document.snapshot(), scope: SceneScope::All };
    let first = |r: &WgpuRasterizer| pipelines(&r.device).snap(&r.device).all().first().unwrap().clone();
    let last = |r: &WgpuRasterizer| pipelines(&r.device).snap(&r.device).all().last().unwrap().clone();
    type Shader<'a> = &'a dyn Fn(&WgpuRasterizer) -> crate::deferred::Deferred<wgpu::ComputePipeline>;
    let cases: [(&str, Shader, bool); 3] = [("reading", &first, true), ("edge", &last, true), ("background reading", &first, false)];
    for (name, shader, stroke) in cases {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.load_object_weights(shipped_weights_bytes()).unwrap();
        test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
        assert!(r.snap_selection_available(extent));
        shader(&r).fail("refused by the driver");
        if stroke {
            assert!(r.request_region(snap_stroke(&document, None)).unwrap());
            let result = test_support::wait_until(name, || {
                test_support::complete(&r);
                r.take_region().ok_or(())
            });
            assert_eq!(result.err(), Some(crate::GpuRasterError::Effect("refused by the driver".into())), "{name}");
        } else {
            r.prepare_object_reading(Some(&source));
            test_support::wait_until(name, || {
                test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
                (!r.snap_selection_available(extent)).then_some(()).ok_or(())
            });
        }
        assert!(!r.region_pending() && r.object_reading_info().is_none(), "{name}: nothing is left running");
        assert!(!r.snap_selection_available(extent), "{name}");
        r.prepare_object_reading(Some(&source));
        test_support::submit_settled(&mut r, test_support::packet(document.scene(), extent));
        assert!(!r.outstanding_terms().iter().any(|(term, _)| *term == "regions"), "{name}: nothing is left waiting");
    }
}

#[test]
fn snap_availability_is_static_headroom_drop_finishes_and_reading_reuses_across_unrelated_changes() {
    let extent = [64, 64];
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

    let mut doc = Document::new(
        PortableId::random(),
        extent[0],
        extent[1],
        DocumentNames { paint: "Art".into(), paper: "Paper".into() },
    );
    let base_layer = doc.scene().order()[0];
    placement::set_source(&mut doc, rgba8_source(extent, |x, _| if x < 32 { [220, 60, 60, 255] } else { [60, 60, 220, 255] }));
    let (_, extra_target) = test_support::add_paint(&mut doc.artwork, "Unrelated", extent);
    let mut doc = Document::from_artwork(doc.artwork).unwrap();
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));

    let ref_source = RegionSource::Scene {
        snapshot: doc.snapshot(),
        scope: SceneScope::Members(vec![base_layer].into()),
    };
    r.prepare_object_reading(Some(&ref_source));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while r.object_reading_info().is_none_or(|i| i.completed_passes < i.encoder_passes) {
        test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));
        test_support::complete(&r);
        assert!(std::time::Instant::now() < deadline, "background object reading did not complete");
    }
    let rev_after_read = r.object_reading_info().unwrap().revision;
    let mut panned = test_support::packet(doc.scene(), extent);
    panned.view.document_to_surface = [2.0, 0.0, 0.0, 2.0, 12.0, -8.0];
    test_support::submit_settled(&mut r, panned);
    assert_eq!(r.object_reading_info().unwrap().revision, rev_after_read);

    let sel = Selection::polygon(vec![
        Point { x: 4.0, y: 4.0 },
        Point { x: 24.0, y: 4.0 },
        Point { x: 24.0, y: 24.0 },
        Point { x: 4.0, y: 24.0 },
    ])
    .unwrap();
    let mut working = doc.working.clone();
    working.selection = Some(sel);
    doc.apply(layer_core::Edit::Working(working)).unwrap();
    let ref_after_sel = RegionSource::Scene {
        snapshot: doc.snapshot(),
        scope: SceneScope::Members(vec![base_layer].into()),
    };
    r.prepare_object_reading(Some(&ref_after_sel));
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));
    assert_eq!(r.object_reading_info().unwrap().revision, rev_after_read);

    let layer_core::authored::SourceTarget::Paint(extra_paint) = extra_target else {
        unreachable!()
    };
    let mut extra_src = doc.artwork.paint.get(extra_paint).unwrap().clone();
    extra_src.base = Some(layer_core::authored::PaintBase::new(
        rgba8_source(extent, |_, _| [0, 255, 0, 255]).into(),
    ));
    let change = layer_core::authored::RecordChange::replace(&doc.artwork.paint, extra_paint, Some(extra_src)).unwrap();
    doc.apply(layer_core::Edit::Paint(change)).unwrap();
    let ref_after_unrelated = RegionSource::Scene {
        snapshot: doc.snapshot(),
        scope: SceneScope::Members(vec![base_layer].into()),
    };
    r.prepare_object_reading(Some(&ref_after_unrelated));
    test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));
    assert_ne!(r.artwork_revision, rev_after_read);
    assert_eq!(r.object_reading_info().unwrap().revision, rev_after_read);

    placement::set_source(&mut doc, rgba8_source(extent, |_, y| if y < 32 { [20, 200, 20, 255] } else { [200, 200, 20, 255] }));
    let ref_after_sampled = RegionSource::Scene {
        snapshot: doc.snapshot(),
        scope: SceneScope::Members(vec![base_layer].into()),
    };
    r.prepare_object_reading(Some(&ref_after_sampled));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while r.object_reading_info().is_none_or(|i| i.revision == rev_after_read || i.completed_passes < i.encoder_passes) {
        test_support::submit_settled(&mut r, test_support::packet(doc.scene(), extent));
        test_support::complete(&r);
        assert!(std::time::Instant::now() < deadline, "renewed reading did not complete");
    }
    assert_ne!(r.object_reading_info().unwrap().revision, rev_after_read);

    let fp_mask = {
        let mut m = vec![0u8; (extent[0] * extent[1]) as usize];
        for y in 8..24u32 {
            for x in 8..24u32 {
                m[(y * extent[0] + x) as usize] = 1;
            }
        }
        selection_from_u8_mask(extent[0], extent[1], &m)
    };
    let req_with_id = |id: u64| SnapSelectionRequest {
        request_id: id,
        source: ref_after_sampled.clone(),
        strokes: Arc::from([SnapStroke { footprint: fp_mask.clone(), adding: true }]),
        points: Arc::from([SnapPoint { x: 16.0, y: 16.0, adding: true }]),
        previous: None,
        antialias: true,
    };

    let drain_before = budget.admit_import(budget.import_headroom_bytes().saturating_sub(1024 * 1024)).unwrap();
    assert!(matches!(
        r.request_region(RegionTask::Snap(Box::new(req_with_id(10)))),
        Err(crate::GpuRasterError::StrokeMemory)
    ));
    drop(drain_before);

    assert!(r.request_region(RegionTask::Snap(Box::new(req_with_id(11)))).unwrap());
    let _ = r.take_region();
    let drain_during = budget.admit_import(budget.import_headroom_bytes().saturating_sub(1024 * 1024)).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let finished = loop {
        if let Some(res) = r.take_region() {
            let RegionOutput::Mask(mask) = res.unwrap() else {
                panic!("expected mask output");
            };
            break Selection::pixels(mask.pixels);
        }
        test_support::complete(&r);
        assert!(std::time::Instant::now() < deadline, "in-flight snap job stalled after headroom drop");
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    drop(drain_during);
    assert!(finished.coverage_at(Point { x: 16.5, y: 16.5 }) > 0.5);
}
