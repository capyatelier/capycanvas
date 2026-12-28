use super::{
    Affine64, FillRule,
    region::{self, Ring},
};
use crate::authored::{Image, text::ImageSampling};
use crate::color::{
    SampleDepth,
    source::SourceImage,
};
use std::sync::{Arc, Mutex, OnceLock, Weak};

const ALPHA_CACHE_LIMIT: usize = 64;

type AlphaCache = Mutex<Vec<(Weak<SourceImage>, Arc<AlphaGrid>)>>;

#[derive(Clone, Copy)]
struct CellContext {
    coeffs: [f64; 4],
    cell: [f64; 4],
    tol_sq: f64,
}

struct ArcSpan {
    ta: f64,
    wa: [f64; 2],
    tb: f64,
    wb: [f64; 2],
    depth: u8,
}

#[derive(Clone, Debug)]
pub struct AlphaGrid {
    pub extent: [u32; 2],
    pub max_alpha: f32,
    samples: Option<Box<[f32]>>,
}

impl AlphaGrid {
    pub fn from_source(source: &Arc<SourceImage>) -> Result<Arc<Self>, String> {
        static CACHE: OnceLock<AlphaCache> = OnceLock::new();
        let cache = CACHE.get_or_init(|| Mutex::new(Vec::new()));
        if let Ok(mut guard) = cache.lock() {
            guard.retain(|(w, _)| w.strong_count() > 0);
            if let Some((_, hit)) = guard.iter().find(|(w, _)| w.as_ptr() == Arc::as_ptr(source)) {
                return Ok(hit.clone());
            }
        }
        let built = Arc::new(Self::decode(source)?);
        if let Ok(mut guard) = cache.lock() {
            guard.retain(|(w, _)| w.strong_count() > 0);
            if guard.len() >= ALPHA_CACHE_LIMIT {
                guard.remove(0);
            }
            guard.push((Arc::downgrade(source), built.clone()));
        }
        Ok(built)
    }

    fn decode(source: &SourceImage) -> Result<Self, String> {
        let [w, h] = source.extent;
        if w == 0 || h == 0 {
            return Ok(Self { extent: [w, h], max_alpha: 0.0, samples: None });
        }
        if !source.interpretation.channels.has_alpha() {
            return Ok(Self { extent: [w, h], max_alpha: 1.0, samples: None });
        }
        let total = usize::try_from(u64::from(w) * u64::from(h)).map_err(|_| "Image extent overflow")?;
        let mut samples = vec![0.0f32; total];
        let mut max_alpha = 0.0f32;
        let mut rows = source.rows();
        let mut row = vec![0u8; source.row_bytes()];
        let channels = source.interpretation.channels.count();
        let depth = source.interpretation.depth;
        let bpc = depth.bytes();
        let bpp = channels * bpc;
        let alpha_off = (channels - 1) * bpc;
        for y in 0..h {
            rows.read(y, &mut row)?;
            let dst_base = (y as usize) * (w as usize);
            for x in 0..w as usize {
                let off = x * bpp + alpha_off;
                let a = match depth {
                    SampleDepth::U8 => f32::from(row[off]) / 255.0,
                    SampleDepth::U16 => f32::from(u16::from_le_bytes([row[off], row[off + 1]])) / 65535.0,
                    SampleDepth::F16 => half::f16::from_le_bytes([row[off], row[off + 1]]).to_f32().clamp(0.0, 1.0),
                    SampleDepth::F32 => f32::from_le_bytes([row[off], row[off + 1], row[off + 2], row[off + 3]]).clamp(0.0, 1.0),
                };
                if a.is_finite() {
                    samples[dst_base + x] = a;
                    if a > max_alpha {
                        max_alpha = a;
                    }
                }
            }
        }
        Ok(Self { extent: [w, h], max_alpha, samples: Some(samples.into()) })
    }

    pub fn texel(&self, x: u32, y: u32) -> f64 {
        match &self.samples {
            None => 1.0,
            Some(buf) => f64::from(buf[(y as usize) * (self.extent[0] as usize) + (x as usize)]),
        }
    }

    pub fn threshold(&self) -> f64 {
        0.5 * f64::from(self.max_alpha)
    }

    pub fn sample_alpha(&self, x: f64, y: f64, sampling: ImageSampling) -> f64 {
        let [w, h] = self.extent;
        if w == 0 || h == 0 || !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        if x < 0.0 || y < 0.0 || x >= f64::from(w) || y >= f64::from(h) {
            return 0.0;
        }
        match sampling {
            ImageSampling::Nearest => {
                let ix = (x.floor() as i64).clamp(0, i64::from(w) - 1) as u32;
                let iy = (y.floor() as i64).clamp(0, i64::from(h) - 1) as u32;
                self.texel(ix, iy)
            }
            ImageSampling::Linear => {
                let fx = x - 0.5;
                let fy = y - 0.5;
                let ix0 = fx.floor() as i64;
                let iy0 = fy.floor() as i64;
                let tx = (fx - ix0 as f64).clamp(0.0, 1.0);
                let ty = (fy - iy0 as f64).clamp(0.0, 1.0);
                let x0 = ix0.clamp(0, i64::from(w) - 1) as u32;
                let x1 = (ix0 + 1).clamp(0, i64::from(w) - 1) as u32;
                let y0 = iy0.clamp(0, i64::from(h) - 1) as u32;
                let y1 = (iy0 + 1).clamp(0, i64::from(h) - 1) as u32;
                let a00 = self.texel(x0, y0);
                let a10 = self.texel(x1, y0);
                let a01 = self.texel(x0, y1);
                let a11 = self.texel(x1, y1);
                let top = a00 + (a10 - a00) * tx;
                let bot = a01 + (a11 - a01) * tx;
                top + (bot - top) * ty
            }
        }
    }
}

fn next_id(counter: &mut u32) -> u32 {
    let id = (*counter).max(1);
    *counter = id.wrapping_add(1).max(1);
    id
}

fn nearest_rings(grid: &AlphaGrid, threshold: f64, next_edge: &mut u32) -> Vec<Ring> {
    let [w, h] = grid.extent;
    let mut rects = Vec::new();
    for y in 0..h {
        let mut x = 0u32;
        while x < w {
            if grid.texel(x, y) < threshold {
                x += 1;
                continue;
            }
            let x0 = x;
            while x < w && grid.texel(x, y) >= threshold {
                x += 1;
            }
            let pts = vec![
                [f64::from(x0), f64::from(y)],
                [f64::from(x), f64::from(y)],
                [f64::from(x), f64::from(y + 1)],
                [f64::from(x0), f64::from(y + 1)],
            ];
            let ids = vec![next_id(next_edge), next_id(next_edge), next_id(next_edge), next_id(next_edge)];
            rects.push(Ring::new(pts, ids));
        }
    }
    region::normalize_shape(&rects, FillRule::NonZero)
}

fn axis_breaks(extent: u32) -> Vec<(f64, u32)> {
    let mut out = Vec::with_capacity(extent as usize + 2);
    out.push((0.0, 0));
    for i in 0..extent {
        out.push((f64::from(i) + 0.5, i));
    }
    out.push((f64::from(extent), extent - 1));
    out
}

fn edge_zero(v0: f64, v1: f64) -> f64 {
    let denom = v1 - v0;
    if denom.abs() <= 1e-18 {
        0.5
    } else {
        (-v0 / denom).clamp(0.0, 1.0)
    }
}

fn push_hyperbola_arc(
    p0: [f64; 2],
    p1: [f64; 2],
    ctx: CellContext,
    arc_id: u32,
    points: &mut Vec<[f64; 2]>,
    edge_ids: &mut Vec<u32>,
) {
    let [a, b, c, d] = ctx.coeffs;
    let [x0, y0, x1, y1] = ctx.cell;
    let dx = x1 - x0;
    let dy = y1 - y0;
    let to_world = |u: f64, v: f64| [x0 + u * dx, y0 + v * dy];
    if d.abs() <= 1e-12 {
        return;
    }
    let by_u = (p1[0] - p0[0]).abs() >= (p1[1] - p0[1]).abs();
    let eval = |s: f64| -> Option<[f64; 2]> {
        if by_u {
            let denom = c + d * s;
            if denom.abs() <= 1e-15 {
                return None;
            }
            let v = (-(a + b * s) / denom).clamp(0.0, 1.0);
            Some([s, v])
        } else {
            let denom = b + d * s;
            if denom.abs() <= 1e-15 {
                return None;
            }
            let u = (-(a + c * s) / denom).clamp(0.0, 1.0);
            Some([u, s])
        }
    };
    let s0 = if by_u { p0[0] } else { p0[1] };
    let s1 = if by_u { p1[0] } else { p1[1] };
    let mut stack = vec![ArcSpan {
        ta: s0,
        wa: to_world(p0[0], p0[1]),
        tb: s1,
        wb: to_world(p1[0], p1[1]),
        depth: 0,
    }];
    while let Some(ArcSpan { ta, wa, tb, wb, depth }) = stack.pop() {
        let tm = 0.5 * (ta + tb);
        let Some(pm) = eval(tm) else {
            continue;
        };
        let wm = to_world(pm[0], pm[1]);
        let seg_x = wb[0] - wa[0];
        let seg_y = wb[1] - wa[1];
        let seg_len_sq = seg_x * seg_x + seg_y * seg_y;
        let dist_sq = if seg_len_sq > 1e-18 {
            let area = (wm[0] - wa[0]) * seg_y - (wm[1] - wa[1]) * seg_x;
            (area * area) / seg_len_sq
        } else {
            (wm[0] - wa[0]).powi(2) + (wm[1] - wa[1]).powi(2)
        };
        if dist_sq > ctx.tol_sq && depth < 12 {
            stack.push(ArcSpan { ta: tm, wa: wm, tb, wb, depth: depth + 1 });
            stack.push(ArcSpan { ta, wa, tb: tm, wb: wm, depth: depth + 1 });
        } else {
            points.push(wm);
            edge_ids.push(arc_id);
        }
    }
}

fn push_cell_poly(
    verts_uv: &[[f64; 2]],
    arcs: &[(usize, [f64; 2], [f64; 2])],
    ctx: CellContext,
    next_edge: &mut u32,
    out: &mut Vec<Ring>,
) {
    let [x0, y0, x1, y1] = ctx.cell;
    let to_world = |p: [f64; 2]| [x0 + p[0] * (x1 - x0), y0 + p[1] * (y1 - y0)];
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(verts_uv.len() + 8);
    let mut edge_ids: Vec<u32> = Vec::with_capacity(verts_uv.len() + 8);
    for (idx, &uv) in verts_uv.iter().enumerate() {
        let wp = to_world(uv);
        let arc_match = arcs.iter().find(|&&(at, _, _)| at == idx);
        let eid = next_id(next_edge);
        if points.last().is_none_or(|&prev| (wp[0] - prev[0]).abs() > 1e-12 || (wp[1] - prev[1]).abs() > 1e-12) {
            points.push(wp);
            edge_ids.push(eid);
        }
        if let Some(&(_, a0, a1)) = arc_match {
            push_hyperbola_arc(a0, a1, ctx, eid, &mut points, &mut edge_ids);
        }
    }
    if points.len() > 1
        && (points[0][0] - points[points.len() - 1][0]).abs() <= 1e-12
        && (points[0][1] - points[points.len() - 1][1]).abs() <= 1e-12
    {
        points.pop();
        edge_ids.pop();
    }
    if points.len() >= 3 {
        let ring = Ring::new(points, edge_ids);
        if ring.signed_area().abs() > 1e-14 {
            out.push(ring);
        }
    }
}

fn solve_bilinear_cell(
    cell: [f64; 4],
    vals: [f64; 4],
    tol_sq: f64,
    next_edge: &mut u32,
    out: &mut Vec<Ring>,
) {
    let [f00, f10, f11, f01] = vals;
    let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let a = f00;
    let b = f10 - f00;
    let c = f01 - f00;
    let d = f11 - f10 - f01 + f00;
    let coeffs = [a, b, c, d];
    if d.abs() > 1e-12 {
        let u_s = -c / d;
        let v_s = -b / d;
        let f_s = a - b * c / d;
        if f_s.abs() <= 1e-12 && u_s > 0.0 && u_s < 1.0 && v_s > 0.0 && v_s < 1.0 {
            let [x0, y0, x1, y1] = cell;
            let xm = x0 + u_s * (x1 - x0);
            let ym = y0 + v_s * (y1 - y0);
            let subs = [
                ([x0, y0, xm, ym], 0.5 * u_s, 0.5 * v_s),
                ([xm, y0, x1, ym], 0.5 * (u_s + 1.0), 0.5 * v_s),
                ([xm, ym, x1, y1], 0.5 * (u_s + 1.0), 0.5 * (v_s + 1.0)),
                ([x0, ym, xm, y1], 0.5 * u_s, 0.5 * (v_s + 1.0)),
            ];
            for (sub, um, vm) in subs {
                if a + b * um + c * vm + d * um * vm >= 0.0 {
                    let pts = vec![[sub[0], sub[1]], [sub[2], sub[1]], [sub[2], sub[3]], [sub[0], sub[3]]];
                    let ids = vec![next_id(next_edge), next_id(next_edge), next_id(next_edge), next_id(next_edge)];
                    out.push(Ring::new(pts, ids));
                }
            }
            return;
        }
    }

    let mut runs: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();
    let mut started_in = false;
    for side in 0..4 {
        let i0 = side;
        let i1 = (side + 1) % 4;
        let v0 = vals[i0];
        let v1 = vals[i1];
        let p0 = corners[i0];
        let p1 = corners[i1];
        let in0 = v0 >= 0.0;
        let in1 = v1 >= 0.0;
        if side == 0 && in0 {
            started_in = true;
        }
        if in0 {
            cur.push(p0);
            if !in1 {
                let t = edge_zero(v0, v1);
                cur.push([p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t]);
                runs.push(std::mem::take(&mut cur));
            }
        } else if in1 {
            let t = edge_zero(v0, v1);
            cur.push([p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t]);
        }
    }
    if !cur.is_empty() {
        if started_in && !runs.is_empty() {
            cur.extend(runs.remove(0));
            runs.insert(0, cur);
        } else {
            runs.push(cur);
        }
    }

    let ctx = CellContext { coeffs, cell, tol_sq };
    if runs.len() == 1 {
        let run = &runs[0];
        if run.len() >= 2 {
            let last = run.len() - 1;
            let arcs = [(last, run[last], run[0])];
            push_cell_poly(run, &arcs, ctx, next_edge, out);
        }
    } else if runs.len() == 2 {
        let f_s = if d.abs() > 1e-12 { a - b * c / d } else { 0.25 * (f00 + f10 + f11 + f01) };
        if f_s >= 0.0 {
            let r0 = &runs[0];
            let r1 = &runs[1];
            let mut merged = Vec::with_capacity(r0.len() + r1.len());
            merged.extend_from_slice(r0);
            let arc0_at = merged.len() - 1;
            merged.extend_from_slice(r1);
            let arc1_at = merged.len() - 1;
            let arcs = [
                (arc0_at, r0[r0.len() - 1], r1[0]),
                (arc1_at, r1[r1.len() - 1], r0[0]),
            ];
            push_cell_poly(&merged, &arcs, ctx, next_edge, out);
        } else {
            for run in &runs {
                if run.len() >= 2 {
                    let last = run.len() - 1;
                    let arcs = [(last, run[last], run[0])];
                    push_cell_poly(run, &arcs, ctx, next_edge, out);
                }
            }
        }
    }
}

fn linear_rings(grid: &AlphaGrid, threshold: f64, tolerance: f64, next_edge: &mut u32) -> Vec<Ring> {
    let [w, h] = grid.extent;
    let xs = axis_breaks(w);
    let ys = axis_breaks(h);
    let tol_sq = tolerance.max(1e-4).powi(2);
    let mut polys: Vec<Ring> = Vec::new();
    for iy in 0..ys.len() - 1 {
        let (y0, sy0) = ys[iy];
        let (y1, sy1) = ys[iy + 1];
        if (y1 - y0).abs() <= 1e-12 {
            continue;
        }
        let mut full_run_start: Option<f64> = None;
        for ix in 0..xs.len() - 1 {
            let (x0, sx0) = xs[ix];
            let (x1, sx1) = xs[ix + 1];
            if (x1 - x0).abs() <= 1e-12 {
                continue;
            }
            let f00 = grid.texel(sx0, sy0) - threshold;
            let f10 = grid.texel(sx1, sy0) - threshold;
            let f11 = grid.texel(sx1, sy1) - threshold;
            let f01 = grid.texel(sx0, sy1) - threshold;
            let all_in = f00 >= 0.0 && f10 >= 0.0 && f11 >= 0.0 && f01 >= 0.0;
            let all_out = f00 < 0.0 && f10 < 0.0 && f11 < 0.0 && f01 < 0.0;
            if all_in {
                full_run_start.get_or_insert(x0);
                continue;
            }
            if let Some(rx0) = full_run_start.take() {
                let pts = vec![[rx0, y0], [x0, y0], [x0, y1], [rx0, y1]];
                let ids = vec![next_id(next_edge), next_id(next_edge), next_id(next_edge), next_id(next_edge)];
                polys.push(Ring::new(pts, ids));
            }
            if all_out {
                continue;
            }
            solve_bilinear_cell([x0, y0, x1, y1], [f00, f10, f11, f01], tol_sq, next_edge, &mut polys);
        }
        if let Some(rx0) = full_run_start.take() {
            let rx1 = xs[xs.len() - 1].0;
            let pts = vec![[rx0, y0], [rx1, y0], [rx1, y1], [rx0, y1]];
            let ids = vec![next_id(next_edge), next_id(next_edge), next_id(next_edge), next_id(next_edge)];
            polys.push(Ring::new(pts, ids));
        }
    }
    region::normalize_shape(&polys, FillRule::NonZero)
}

pub fn image_coverage_rings(
    image: &Image,
    sampling: ImageSampling,
    transform: Affine64,
    tolerance: f64,
    next_edge: &mut u32,
) -> Vec<Ring> {
    let [a, b, c, d, _, _] = transform.0;
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() <= 1e-18 {
        return Vec::new();
    }
    let Ok(grid) = AlphaGrid::from_source(image.storage()) else {
        return Vec::new();
    };
    if grid.max_alpha <= 0.0 || grid.extent[0] == 0 || grid.extent[1] == 0 {
        return Vec::new();
    }
    let threshold = grid.threshold();
    let local_rings = if grid.samples.is_none() {
        let w = f64::from(grid.extent[0]);
        let h = f64::from(grid.extent[1]);
        let ids = vec![next_id(next_edge), next_id(next_edge), next_id(next_edge), next_id(next_edge)];
        vec![Ring::new(vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], ids)]
    } else {
        let local_tol = tolerance / transform.max_scale().max(1e-6);
        match sampling {
            ImageSampling::Nearest => nearest_rings(&grid, threshold, next_edge),
            ImageSampling::Linear => linear_rings(&grid, threshold, local_tol, next_edge),
        }
    };
    local_rings.into_iter().map(|r| r.map_affine(transform)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::source::rgba8_source;

    fn img_from_alpha(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Image {
        Image::new(rgba8_source([w, h], move |x, y| [0, 0, 255, f(x, y)]))
    }

    fn total_area(rings: &[Ring]) -> f64 {
        rings.iter().map(Ring::signed_area).sum()
    }

    #[test]
    fn image_coverage_handles_40_percent_127_vs_128_exact_half_and_saddles() {
        let mut eid = 1u32;
        let title_40 = img_from_alpha(4, 4, |x, y| if (1..3).contains(&x) && (1..3).contains(&y) { 102 } else { 0 });
        let r40_near = image_coverage_rings(&title_40, ImageSampling::Nearest, Affine64::default(), 0.05, &mut eid);
        assert_eq!(r40_near.len(), 1);
        assert!((total_area(&r40_near) - 4.0).abs() < 1e-5);

        let split_127_128 = img_from_alpha(3, 1, |x, _| match x {
            0 => 255,
            1 => 128,
            _ => 127,
        });
        let r_split = image_coverage_rings(&split_127_128, ImageSampling::Nearest, Affine64::default(), 0.05, &mut eid);
        assert_eq!(r_split.len(), 1);
        assert!((total_area(&r_split) - 2.0).abs() < 1e-5);

        let exact_half = img_from_alpha(2, 1, |x, _| if x == 0 { 200 } else { 100 });
        let r_half = image_coverage_rings(&exact_half, ImageSampling::Nearest, Affine64::default(), 0.05, &mut eid);
        assert_eq!(r_half.len(), 1);
        assert!((total_area(&r_half) - 2.0).abs() < 1e-5);

        let saddle_sep = img_from_alpha(2, 2, |x, y| match (x, y) {
            (0, 0) => 255,
            (1, 1) => 200,
            _ => 20,
        });
        let r_sep = image_coverage_rings(&saddle_sep, ImageSampling::Linear, Affine64::default(), 0.01, &mut eid);
        assert_eq!(r_sep.len(), 2, "separated saddle with f_s < 0 must produce two disjoint regions");
        assert!(total_area(&r_sep) > 0.5 && total_area(&r_sep) < 2.0);

        let saddle_conn = img_from_alpha(2, 2, |x, y| if (x == 0 && y == 0) || (x == 1 && y == 1) { 255 } else { 100 });
        let r_conn = image_coverage_rings(&saddle_conn, ImageSampling::Linear, Affine64::default(), 0.01, &mut eid);
        assert_eq!(r_conn.len(), 1, "connected saddle with f_s > 0 must join diagonally");
        assert!(total_area(&r_conn) > 2.0 && total_area(&r_conn) < 4.0);

        let saddle_exact = img_from_alpha(2, 2, |x, y| if (x == 0 && y == 0) || (x == 1 && y == 1) { 254 } else { 0 });
        let r_exact = image_coverage_rings(&saddle_exact, ImageSampling::Linear, Affine64::default(), 0.01, &mut eid);
        assert_eq!(r_exact.len(), 2, "exact saddle contact must keep sectors separate");

        let clear = img_from_alpha(4, 4, |_, _| 0);
        assert!(image_coverage_rings(&clear, ImageSampling::Linear, Affine64::default(), 0.05, &mut eid).is_empty());
        assert!(image_coverage_rings(&title_40, ImageSampling::Nearest, Affine64([0., 0., 0., 0., 0., 0.]), 0.05, &mut eid).is_empty());
    }
}
