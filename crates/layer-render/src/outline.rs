//! Brush-asset geometry for a display-only cursor, never canvas rasterization.
//! Traced once from the original R8 asset, not from a GPU readback.

use std::collections::BTreeMap;

/// Closed contours in normalized tip coordinates [-1, 1].
pub type TipOutline = Vec<Vec<[f32; 2]>>;

const TOLERANCE_TEXELS: f64 = 1.0;

/// Trace the 10% coverage silhouette, including holes. Clip to the same unit
/// disk as the brush shader. Each closed contour keeps only the traced
/// vertices it needs to stay within one texel of the traced staircase.
pub fn mask_outline(width: u32, height: u32, stride: u32, pixels: &[u8]) -> TipOutline {
    trace(width, height, stride, pixels)
        .into_iter()
        .map(|contour| {
            simplify(&contour)
                .into_iter()
                .map(|[x, y]| {
                    [
                        x as f32 * 2.0 / width as f32 - 1.0,
                        y as f32 * 2.0 / height as f32 - 1.0,
                    ]
                })
                .collect()
        })
        .collect()
}

fn trace(width: u32, height: u32, stride: u32, pixels: &[u8]) -> Vec<Vec<[i32; 2]>> {
    if width == 0
        || height == 0
        || stride < width
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || (stride as usize)
            .checked_mul(height as usize)
            .is_none_or(|n| n > pixels.len())
    {
        return Vec::new();
    }
    let inside = |x: i32, y: i32| {
        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
            return false;
        }
        let u = (x as f32 + 0.5) * 2.0 / width as f32 - 1.0;
        let v = (y as f32 + 0.5) * 2.0 / height as f32 - 1.0;
        u * u + v * v < 1.0 && pixels[(y as u32 * stride + x as u32) as usize] >= 26
    };
    let mut edges: BTreeMap<[i32; 2], Vec<[i32; 2]>> = BTreeMap::new();
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            if !inside(x, y) {
                continue;
            }
            for (neighbor, from, to) in [
                ([x, y - 1], [x, y], [x + 1, y]),
                ([x + 1, y], [x + 1, y], [x + 1, y + 1]),
                ([x, y + 1], [x + 1, y + 1], [x, y + 1]),
                ([x - 1, y], [x, y + 1], [x, y]),
            ] {
                if !inside(neighbor[0], neighbor[1]) {
                    edges.entry(from).or_default().push(to);
                }
            }
        }
    }
    let mut contours = Vec::new();
    while let Some((&start, _)) = edges.first_key_value() {
        let mut path = vec![start];
        let mut point = start;
        loop {
            let next = edges.get_mut(&point).unwrap().pop().unwrap();
            if edges[&point].is_empty() {
                edges.remove(&point);
            }
            path.push(next);
            point = next;
            if point == start {
                break;
            }
        }
        contours.push(path);
    }
    contours
}

fn simplify(contour: &[[i32; 2]]) -> Vec<[i32; 2]> {
    let points = &contour[..contour.len().saturating_sub(1)];
    let n = points.len();
    if n <= 3 {
        return contour.to_vec();
    }
    let at = |index: usize| points[index % n];
    let farthest = |from: usize, to: usize| {
        (from + 1..to)
            .map(|index| (index, deviation(at(index), at(from), at(to))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
    };
    let (opposite, _) = farthest(0, n).unwrap();
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[opposite] = true;
    let mut spans = vec![(0, opposite), (opposite, n)];
    while let Some((from, to)) = spans.pop() {
        if let Some((index, distance)) = farthest(from, to)
            && distance > TOLERANCE_TEXELS
        {
            keep[index] = true;
            spans.extend([(from, index), (index, to)]);
        }
    }
    if keep.iter().filter(|&&kept| kept).count() < 3
        && let Some((index, _)) = [farthest(0, opposite), farthest(opposite, n)]
            .into_iter()
            .flatten()
            .max_by(|a, b| a.1.total_cmp(&b.1))
    {
        keep[index] = true;
    }
    points
        .iter()
        .zip(keep)
        .filter_map(|(&point, kept)| kept.then_some(point))
        .chain([points[0]])
        .collect()
}

fn deviation(point: [i32; 2], from: [i32; 2], to: [i32; 2]) -> f64 {
    let [px, py, ax, ay, bx, by] =
        [point[0], point[1], from[0], from[1], to[0], to[1]].map(f64::from);
    let [dx, dy] = [bx - ax, by - ay];
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - ax - t * dx).hypot(py - ay - t * dy)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segments(outline: &TipOutline) -> usize {
        outline.iter().map(Vec::len).sum()
    }

    fn signed_area(contour: &[[i32; 2]]) -> i64 {
        contour
            .windows(2)
            .map(|pair| {
                i64::from(pair[0][0]) * i64::from(pair[1][1])
                    - i64::from(pair[1][0]) * i64::from(pair[0][1])
            })
            .sum()
    }

    fn cloth_pad() -> (u32, u32, Vec<u8>) {
        layer_core::tip_masks::builtin_tip_pixels(
            layer_core::tip_masks::CLOTH_PAD_NATURAL_TIP_ASSET,
        )
        .unwrap()
    }

    fn noisy_disk() -> (u32, u32, Vec<u8>) {
        let size = 256u32;
        let mut seed = 0x9e37_79b9_u32;
        let pixels = (0..size * size)
            .map(|index| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let [x, y] =
                    [index % size, index / size].map(|v| v as f32 + 0.5 - size as f32 / 2.0);
                let radius =
                    90.0 + 8.0 * (5.0 * y.atan2(x)).sin() + (seed % 1000) as f32 / 1000.0 * 6.0
                        - 3.0;
                if x.hypot(y) < radius { 255 } else { 0 }
            })
            .collect();
        (size, size, pixels)
    }

    #[test]
    fn mask_contours_include_holes_and_remain_closed() {
        let mut pixels = vec![0; 64];
        for y in 2..6 {
            for x in 2..6 {
                pixels[y * 8 + x] = 255;
            }
        }
        pixels[3 * 8 + 3] = 0;
        let paths = mask_outline(8, 8, 8, &pixels);
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|p| p.first() == p.last()));
        assert!(paths.iter().all(|p| p.len() <= 6));
        assert!(mask_outline(8, 8, 8, &[0; 64]).is_empty());
    }

    #[test]
    fn textured_tips_trace_a_bounded_number_of_segments() {
        let (width, height, pixels) = cloth_pad();
        let outline = mask_outline(width, height, width, &pixels);
        assert_eq!(outline.len(), trace(width, height, width, &pixels).len());
        assert!(segments(&outline) <= 9_000, "{}", segments(&outline));
        let (width, height, pixels) = noisy_disk();
        let outline = mask_outline(width, height, width, &pixels);
        assert!(segments(&outline) <= 1_000, "{}", segments(&outline));
    }

    #[test]
    fn simplified_vertices_lie_on_the_trace_within_a_texel_of_it() {
        for (width, height, pixels) in [cloth_pad(), noisy_disk()] {
            for contour in trace(width, height, width, &pixels) {
                let simple = simplify(&contour);
                assert_eq!(simple.first(), simple.last());
                assert!(simple.len() >= 4);
                let mut start = 0;
                for pair in simple.windows(2) {
                    let end = start
                        + 1
                        + contour[start + 1..]
                            .iter()
                            .position(|&point| point == pair[1])
                            .unwrap();
                    assert!(
                        contour[start..=end]
                            .iter()
                            .all(|&point| deviation(point, pair[0], pair[1]) <= TOLERANCE_TEXELS)
                    );
                    start = end;
                }
                assert_eq!(start, contour.len() - 1);
            }
        }
    }

    #[test]
    fn holes_and_separate_shapes_survive_simplification() {
        let size = 128;
        let pixels: Vec<u8> = (0..size * size)
            .map(|index| {
                let [x, y] = [index % size, index / size].map(|v| v as f32 + 0.5);
                let ring = (x - 44.0).hypot(y - 64.0);
                let dot = (x - 92.0).hypot(y - 64.0);
                if (8.0..30.0).contains(&ring) || dot < 12.0 {
                    255
                } else {
                    0
                }
            })
            .collect();
        let traced = trace(size, size, size, &pixels);
        assert_eq!(traced.len(), 3);
        let areas: Vec<_> = traced
            .iter()
            .map(|contour| (signed_area(contour), signed_area(&simplify(contour))))
            .collect();
        assert_eq!(areas.iter().filter(|(traced, _)| *traced < 0).count(), 1);
        for (traced, simple) in areas {
            assert_eq!(traced.signum(), simple.signum());
            assert!(
                (traced - simple).abs() * 10 <= traced.abs(),
                "{traced} {simple}"
            );
        }
        assert_eq!(mask_outline(size, size, size, &pixels).len(), 3);
    }

    #[test]
    fn a_round_tip_stays_a_good_circle() {
        let size = 256u32;
        let [contour]: [_; 1] = trace(size, size, size, &vec![255; (size * size) as usize])
            .try_into()
            .unwrap();
        let simple = simplify(&contour);
        let radius = |[x, y]: [f64; 2]| (x - 128.0).hypot(y - 128.0);
        for pair in simple.windows(2) {
            let [a, b] = [pair[0], pair[1]].map(|p| p.map(f64::from));
            for t in [0.0, 0.25, 0.5, 0.75] {
                let point = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                assert!((radius(point) - 128.0).abs() <= 1.5, "{point:?}");
            }
        }
        assert!(simple.len() <= 80, "{}", simple.len());
    }
}
