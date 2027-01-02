use super::tiles::{self, Frame, LevelGeometry, capsule, capsule_distance};
use super::{Arena, Batch, Kernel, Layer, Pool};
use layer_core::authored::vector::*;
use layer_core::color::{RgbColor, RgbSpace};
use std::sync::Arc;

const SIZE: u32 = 256;

impl Batch {
    pub fn command_count(&self) -> usize { self.commands.len() }
    pub fn bytes(&self) -> usize { 32 + self.tiles.len() * 16 + self.commands.len() * 16 + self.colors.len() * 16 }
}
impl Pool {
    pub fn new(limit_bytes: u64) -> Self { Self::charged(limit_bytes, &Default::default()) }
    pub fn used_words(&self) -> u32 { self.capacity - self.free.values().sum::<u32>() }
    pub fn storage_bytes(&self) -> u64 { self.buffer.as_ref().map_or(0, wgpu::Buffer::size) }
}
impl Arena {
    pub fn storage_bytes(&self) -> u64 { self.buffer.as_ref().map_or(0, wgpu::Buffer::size) }
}

fn paint(rgba: [f32; 4]) -> Paint { Paint::color(RgbColor::new(Default::default(), rgba).unwrap()) }
fn smooth(points: &[[f64; 2]], closed: bool) -> Subpath {
    let n = points.len();
    let anchors: Vec<_> = (0..n).map(|i| {
        let previous = points[if i == 0 { if closed { n - 1 } else { 0 } } else { i - 1 }];
        let next = points[if i + 1 == n { if closed { 0 } else { n - 1 } } else { i + 1 }];
        let tangent = [(next[0] - previous[0]) / 6., (next[1] - previous[1]) / 6.];
        Anchor::new(points[i], [-tangent[0], -tangent[1]], tangent, AnchorKind::SMOOTH)
    }).collect();
    Subpath::new(&anchors, closed)
}
fn path(subpaths: Vec<Subpath>, entries: Vec<PaintEntry>, rule: FillRule) -> PathItem {
    let mut item = PathItem::new(ItemId(1), Arc::new(PathGeometry::new(subpaths).unwrap()), Arc::new(Style::new(entries)));
    item.fill_rule = rule;
    item
}
fn frame(level: u32) -> Frame { let scale = 1. / f64::from(1 << level); Frame { scale, origin: [0.; 2], transform: Default::default(), clip: [-4, -4, 64, 64] } }
fn stroke(width: f64, cap: Cap, join: Join, profile: Option<WidthProfile>) -> PaintEntry {
    let mut stroke = Stroke::new(paint([0.1, 0.2, 0.9, 1.]), width);
    stroke.cap = cap; stroke.join = join; stroke.profile = profile.map(Arc::new);
    PaintEntry::Stroke(stroke)
}
fn round_stroke(width: f64, profile: Option<WidthProfile>) -> PaintEntry { stroke(width, Cap::Round, Join::Round, profile) }

fn scenes() -> Vec<(&'static str, PathItem)> {
    let star: Vec<[f64; 2]> = (0..10).map(|i| { let a = i as f64 * std::f64::consts::PI / 5.; let r = if i % 2 == 0 { 100. } else { 38. }; [128. + r * a.sin(), 130. - r * a.cos()] }).collect();
    let corners = |points: &[[f64; 2]], closed| Subpath::new(&points.iter().map(|p| Anchor::corner(*p)).collect::<Vec<_>>(), closed);
    let fill = |rgba| PaintEntry::Fill(Fill { paint: paint(rgba), unknown: None });
    let blob = smooth(&[[40., 60.], [200., 30.], [230., 190.], [120., 240.], [20., 170.]], true);
    let hole = smooth(&[[90., 110.], [150., 100.], [160., 160.], [100., 170.]], true);
    let open_point = || corners(&[[0., 0.]], false);
    vec![
        ("nonzero star", path(vec![corners(&star, true)], vec![fill([0.8, 0.3, 0.1, 1.])], FillRule::NonZero)),
        ("even-odd pentagram", path(vec![corners(&(0..5).map(|i| star[(i * 4) % 10]).collect::<Vec<_>>(), true)], vec![fill([0.2, 0.6, 0.3, 0.8])], FillRule::EvenOdd)),
        ("curved compound", path(vec![blob.clone(), hole], vec![fill([0.3, 0.3, 0.7, 1.])], FillRule::EvenOdd)),
        ("hairline and wide strokes", path(vec![smooth(&[[10., 20.], [120., 60.], [240., 30.]], false), smooth(&[[20., 200.], [128., 140.], [236., 210.]], false)],
            vec![round_stroke(0.4, None)], FillRule::NonZero)),
        ("tapered ink", path(vec![smooth(&[[30., 40.], [90., 200.], [170., 60.], [230., 220.]], false)],
            vec![round_stroke(14., Some(WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 0.), WidthKnot::new(1, 0.5, 1., 1.), WidthKnot::new(2, 1., 0.05, 0.05)]).unwrap()))], FillRule::NonZero)),
        ("straight pressure peak", path(vec![corners(&[[30., 128.], [220., 128.]], false)],
            vec![round_stroke(40., Some(WidthProfile::new(vec![WidthKnot::new(0, 0., 0.1, 0.1), WidthKnot::new(0, 0.5, 1., 1.), WidthKnot::new(0, 1., 0.1, 0.1)]).unwrap()))], FillRule::NonZero)),
        ("thick round stroke over fill", path(vec![blob], vec![fill([0.9, 0.9, 0.2, 1.]), round_stroke(40., None)], FillRule::NonZero)),
        ("miter outline", path(vec![corners(&[[30., 200.], [128., 40.], [226., 200.]], false)], vec![PaintEntry::Stroke(Stroke::new(paint([0., 0., 0., 1.]), 12.))], FillRule::NonZero)),
        ("bevel zigzag with square caps", path(vec![corners(&[[20., 60.], [80., 200.], [140., 40.], [200., 210.], [240., 90.]], false)], vec![stroke(14., Cap::Square, Join::Bevel, None)], FillRule::NonZero)),
        ("closed miter star", path(vec![corners(&star, true)], vec![stroke(10., Cap::Butt, Join::Miter, None)], FillRule::NonZero)),
        ("rounded rectangle outline", PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![open_point()]).unwrap()), Arc::new(Style::new(vec![fill([0.9, 0.8, 0.3, 0.9]), stroke(12., Cap::Butt, Join::Miter, None)])))
            .with_shape(LiveShape { kind: ShapeKind::Rectangle { radii: [0., 20., 40., 8.] }, center: [128., 128.], size: [180., 120.], rotation: 0.3 }).unwrap()),
        ("one-sided round caps on miter joins", path(vec![corners(&[[30., 50.], [120., 210.], [150., 60.], [230., 120.]], false), smooth(&[[20., 230.], [200., 236.]], false)],
            vec![stroke(16., Cap::Round, Join::Miter, Some(WidthProfile::new(vec![WidthKnot::new(0, 0., 0., 1.), WidthKnot::new(2, 1., 1., 0.2), WidthKnot::new(3, 1., 0.5, 0.5)]).unwrap()))], FillRule::NonZero)),
        ("round joins with butt caps", path(vec![corners(&[[30., 200.], [90., 40.], [170., 220.], [230., 60.]], false)], vec![stroke(18., Cap::Butt, Join::Round, None)], FillRule::NonZero)),
        ("round dots in one path", path(vec![corners(&[[60., 60.]], false), corners(&[[180., 90.]], false), corners(&[[120., 200.], [120., 200.]], false)], vec![round_stroke(30., None)], FillRule::NonZero)),
        ("square dot and a closed two-anchor lens", path(vec![corners(&[[50., 50.]], false), smooth(&[[80., 190.], [200., 140.]], true)], vec![stroke(12., Cap::Square, Join::Miter, None)], FillRule::NonZero)),
        ("a corner past its miter limit", path(vec![corners(&[[30., 60.], [230., 90.], [30., 120.]], false)], vec![PaintEntry::Stroke(Stroke { miter_limit: 1.5, ..Stroke::new(paint([0.4, 0.1, 0.6, 1.]), 14.) })], FillRule::NonZero)),
        ("fill under a zero-width outline", path(vec![smooth(&[[60., 60.], [200., 80.], [150., 220.]], true)], vec![fill([0.2, 0.7, 0.7, 1.]), round_stroke(0., None)], FillRule::NonZero)),
    ]
}

fn colors(item: &PathItem) -> Vec<[f32; 4]> {
    item.style.entries.iter().map(|e| {
        let rgba = match e { PaintEntry::Fill(f) => f.paint.rgb(), PaintEntry::Stroke(s) => s.paint.rgb(), _ => None }.unwrap().rgba;
        [rgba[0] * rgba[3], rgba[1] * rgba[3], rgba[2] * rgba[3], rgba[3]]
    }).collect()
}

fn emulate(batch: &Batch, pool: &[u32]) -> Vec<[f64; 4]> {
    let mut out = vec![[0.; 4]; (SIZE * SIZE) as usize];
    for tile in &batch.tiles {
        for py in 0..16 { for px in 0..16 {
            let mut color = [0f64; 4];
            let mut stroke = 0f64;
            for command in &batch.commands[tile[2] as usize..tile[3] as usize] {
                let [header, start, backdrop, palette] = *command;
                let (kind, count) = (header & 15, header >> 8);
                let coverage = match kind {
                    0 => 1.,
                    3 => {
                        for i in 0..count {
                            let c = capsule(&pool[(start + i * 3) as usize..]);
                            let thin = (c[5] + c[6]).min(1.);
                            let at = [(i64::from(tile[0] + px) + batch.origin[0]) as f64 + 0.5, (i64::from(tile[1] + py) + batch.origin[1]) as f64 + 0.5];
                            stroke = stroke.max((0.5 - capsule_distance(at, &c)).clamp(0., 1.) * thin);
                        }
                        if header & tiles::CONTINUE != 0 { continue; }
                        std::mem::take(&mut stroke)
                    }
                    _ => {
                        let mut acc = f64::from(backdrop as i32);
                        for i in 0..count {
                            let packed = [pool[(start + i * 2) as usize], pool[(start + i * 2 + 1) as usize]];
                            let p0 = [f64::from(packed[0] & 0xffff) / 2048., f64::from(packed[0] >> 16) / 2048.];
                            let p1 = [f64::from(packed[1] & 0xffff) / 2048., f64::from(packed[1] >> 16) / 2048.];
                            let d = [p1[0] - p0[0], p1[1] - p0[1]];
                            let y = p0[1] - py as f64;
                            let (y0, y1) = (y.clamp(0., 1.), (y + d[1]).clamp(0., 1.));
                            let dy = y0 - y1;
                            if dy != 0. {
                                let (t0, t1) = ((y0 - y) / d[1], (y1 - y) / d[1]);
                                let start = p0[0] - px as f64;
                                let (x0, x1) = (start + t0 * d[0], start + t1 * d[0]);
                                let (xmin, xmax) = (x0.min(x1).min(1.) - 1e-9, x0.max(x1));
                                let b = xmax.min(1.); let c = b.max(0.); let dd = xmin.max(0.);
                                acc += (b + 0.5 * (dd * dd - c * c) - xmin) / (xmax - xmin) * dy;
                            }
                            let edge = if packed[0] & 0xffff == 0 { p0[1] } else if packed[1] & 0xffff == 0 { p1[1] } else { 1e9 };
                            acc += d[0].signum() * (py as f64 - edge + 1.).clamp(0., 1.) * f64::from(u8::from(d[0] != 0.));
                        }
                        if kind == 2 { (acc - 2. * (0.5 * acc).round()).abs() } else { acc.abs().min(1.) }
                    }
                };
                let source = batch.colors[palette as usize].map(|v| f64::from(v) * coverage);
                for k in 0..4 { color[k] = source[k] + color[k] * (1. - source[3]); }
            }
            let (x, y) = (tile[0] + px, tile[1] + py);
            if (0..SIZE as i32).contains(&x) && (0..SIZE as i32).contains(&y) { out[(y as u32 * SIZE + x as u32) as usize] = color; }
        }}
    }
    out
}

type FineGeometry = (Vec<Vec<[f64; 2]>>, Vec<(Vec<([f64; 2], [f64; 2])>, bool)>);
fn fine(item: &PathItem, level: u32) -> FineGeometry {
    let scale = 1. / f64::from(1 << level);
    let map = |p: [f64; 2]| [p[0] * scale, p[1] * scale];
    let stroke = item.style.strokes().next();
    let mut rings = Vec::new();
    let mut lines = Vec::new();
    let mut base = 0u32;
    for subpath in item.geometry.subpaths() {
        let width = |s: u32, t: f64| stroke.map_or([0.; 2], |k| k.profile.as_ref().map_or([1.; 2], |w| w.at(s, t)).map(|f| f * k.width * 0.5 * scale));
        let mut ring = vec![map(subpath.anchor(0).point())];
        let mut line = vec![(map(subpath.anchor(0).point()), width(base, 0.))];
        for (i, segment) in subpath.segments().enumerate() {
            let mapped = segment.map(map);
            let mut parameters = Vec::new();
            mapped.flatten(0.002, |p, t| { ring.push(p); parameters.push(t); });
            if let Some(profile) = stroke.and_then(|s| s.profile.as_ref()) {
                parameters.extend(profile.segment_knots(base + i as u32).iter().map(WidthKnot::t));
                parameters.extend((1..64).map(|k| f64::from(k) / 64.));
                parameters.sort_by(f64::total_cmp);
                parameters.dedup();
            }
            for t in parameters { line.push((mapped.point(t), width(base + i as u32, t))); }
        }
        base += subpath.segment_count() as u32;
        rings.push(ring);
        lines.push((line, subpath.closed));
    }
    (rings, lines)
}
fn winding(rings: &[Vec<[f64; 2]>], p: [f64; 2]) -> i32 {
    let mut w = 0;
    for ring in rings { for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        if (a[1] <= p[1]) != (b[1] <= p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if x < p[0] { w += if b[1] < a[1] { 1 } else { -1 }; }
        }
    }}
    w
}

enum Piece { Polygon(Vec<[f64; 2]>), Disc([f64; 2], f64) }
impl Piece {
    fn bounds(&self) -> [f64; 4] {
        match self {
            Piece::Polygon(points) => points.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])]),
            Piece::Disc(c, r) => [c[0] - r, c[1] - r, c[0] + r, c[1] + r],
        }
    }
    fn contains(&self, p: [f64; 2]) -> bool {
        match self {
            Piece::Polygon(points) => winding(std::slice::from_ref(points), p) != 0,
            Piece::Disc(c, r) => (p[0] - c[0]).hypot(p[1] - c[1]) <= *r,
        }
    }
}
fn offset(p: [f64; 2], n: [f64; 2], s: f64) -> [f64; 2] { [p[0] + n[0] * s, p[1] + n[1] * s] }
fn sector(center: [f64; 2], from: [f64; 2], sweep: f64, radius: f64) -> Piece {
    let start = from[1].atan2(from[0]);
    Piece::Polygon(std::iter::once(center).chain((0..=64).map(|k| { let a = start + sweep * f64::from(k) / 64.; [center[0] + radius * a.cos(), center[1] + radius * a.sin()] })).collect())
}
fn stroke_pieces(line: &[([f64; 2], [f64; 2])], closed: bool, stroke: &Stroke) -> Vec<Piece> {
    let mut points = line.to_vec();
    points.dedup_by(|a, b| (a.0[0] - b.0[0]).hypot(a.0[1] - b.0[1]) < 1e-9);
    if closed && points.len() > 2 && (points[0].0[0] - points[points.len() - 1].0[0]).hypot(points[0].0[1] - points[points.len() - 1].0[1]) < 1e-9 { points.pop(); }
    let n = points.len();
    let cap = |(p, [l, r]): ([f64; 2], [f64; 2]), o: [f64; 2]| {
        let (normal, h) = ([o[1], -o[0]], (l + r) * 0.5);
        match stroke.cap {
            Cap::Butt => None,
            Cap::Square => Some(Piece::Polygon(vec![offset(p, normal, l), offset(offset(p, normal, l), o, h), offset(offset(p, normal, -r), o, h), offset(p, normal, -r)])),
            Cap::Round => Some(sector(offset(p, normal, (l - r) * 0.5), normal, std::f64::consts::PI, h)),
        }
    };
    if n == 1 {
        let (p, [l, r]) = points[0];
        let h = (l + r) * 0.5;
        return match stroke.cap {
            Cap::Butt => Vec::new(),
            Cap::Square => vec![Piece::Polygon(vec![[p[0] - h, p[1] - h], [p[0] + h, p[1] - h], [p[0] + h, p[1] + h], [p[0] - h, p[1] + h]])],
            Cap::Round => vec![Piece::Disc(p, h)],
        };
    }
    let closed = closed && n > 2;
    let direction = |i: usize| { let (a, b) = (points[i % n].0, points[(i + 1) % n].0); let l = (b[0] - a[0]).hypot(b[1] - a[1]); [(b[0] - a[0]) / l, (b[1] - a[1]) / l] };
    let left = |d: [f64; 2]| [d[1], -d[0]];
    let mut pieces = Vec::new();
    for i in 0..if closed { n } else { n - 1 } {
        let ((a, wa), (b, wb)) = (points[i], points[(i + 1) % n]);
        let normal = left(direction(i));
        pieces.push(Piece::Polygon(vec![offset(a, normal, wa[0]), offset(b, normal, wb[0]), offset(b, normal, -wb[1]), offset(a, normal, -wa[1])]));
    }
    for i in if closed { 0..n } else { 1..n - 1 } {
        let (p, w) = points[i];
        let (d0, d1) = (direction(i + n - 1), direction(i));
        let (n0, n1) = (left(d0), left(d1));
        let side = if d1[0] * n0[0] + d1[1] * n0[1] < 0. { 1. } else { -1. };
        let (width, inner) = if side > 0. { (w[0], w[1]) } else { (w[1], w[0]) };
        let (e0, e1) = (offset(p, n0, side * width), offset(p, n1, side * width));
        pieces.push(Piece::Polygon(vec![p, offset(p, n0, -side * inner), offset(p, n1, -side * inner)]));
        let cos = 1. + n0[0] * n1[0] + n0[1] * n1[1];
        pieces.push(match stroke.join {
            Join::Round => sector(p, [n0[0] * side, n0[1] * side], (n0[0] * n1[1] - n0[1] * n1[0]).atan2(n0[0] * n1[0] + n0[1] * n1[1]), width),
            Join::Miter if (2. / cos).sqrt() <= stroke.miter_limit => Piece::Polygon(vec![p, e0, offset(p, [n0[0] + n1[0], n0[1] + n1[1]], side * width / cos), e1]),
            _ => Piece::Polygon(vec![p, e0, e1]),
        });
    }
    if !closed {
        let (end, start) = (direction(n - 2), direction(0));
        pieces.extend(cap(points[n - 1], end));
        pieces.extend(cap((points[0].0, [points[0].1[1], points[0].1[0]]), [-start[0], -start[1]]));
    }
    pieces
}
fn inside_stroke(segments: &[[([f64; 2], [f64; 2]); 2]], p: [f64; 2]) -> bool {
    segments.iter().any(|w| {
        let (a, b) = (w[0].0, w[1].0);
        let d = [b[0] - a[0], b[1] - a[1]];
        let l2 = d[0] * d[0] + d[1] * d[1];
        let t = if l2 > 0. { (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0., 1.) } else { 0. };
        let q = [a[0] + d[0] * t - p[0], a[1] + d[1] * t - p[1]];
        (q[0] * q[0] + q[1] * q[1]).sqrt() <= w[0].1[0] + (w[1].1[0] - w[0].1[0]) * t
    })
}
fn reference(item: &PathItem, level: u32) -> Vec<[f64; 4]> {
    let (rings, lines) = fine(item, level);
    let colors = colors(item);
    let pieces: Vec<(Piece, [f64; 4])> = item.style.strokes().next().filter(|s| s.join != Join::Round || s.cap != Cap::Round)
        .map(|s| lines.iter().flat_map(|(line, closed)| stroke_pieces(line, *closed, s)).map(|piece| { let b = piece.bounds(); (piece, b) }).collect()).unwrap_or_default();
    let segments: Vec<_> = lines.iter().flat_map(|(line, _)| {
        if line.len() == 1 { vec![[line[0], line[0]]] } else { line.windows(2).map(|w| [w[0], w[1]]).collect() }
    }).collect();
    let n = 8;
    (0..SIZE * SIZE).map(|i| {
        let (x, y) = (f64::from(i % SIZE), f64::from(i / SIZE));
        let near: Vec<&Piece> = pieces.iter().filter(|(_, b)| b[0] <= x + 1. && b[2] >= x && b[1] <= y + 1. && b[3] >= y).map(|(piece, _)| piece).collect();
        let near_strokes: Vec<_> = segments.iter().copied().filter(|w| {
            let r = w[0].1[0].max(w[1].1[0]);
            w[0].0[0].min(w[1].0[0]) - r <= x + 1. && w[0].0[0].max(w[1].0[0]) + r >= x
                && w[0].0[1].min(w[1].0[1]) - r <= y + 1. && w[0].0[1].max(w[1].0[1]) + r >= y
        }).collect();
        let mut color = [0f64; 4];
        for (entry, paint) in item.style.entries.iter().enumerate() {
            let mut hits = 0;
            for sy in 0..n { for sx in 0..n {
                let p = [x + (sx as f64 + 0.5) / n as f64, y + (sy as f64 + 0.5) / n as f64];
                let inside = match paint {
                    PaintEntry::Fill(_) => { let w = winding(&rings, p); if item.fill_rule == FillRule::EvenOdd { w % 2 != 0 } else { w != 0 } }
                    _ if pieces.is_empty() => inside_stroke(&near_strokes, p),
                    _ => near.iter().any(|piece| piece.contains(p)),
                };
                hits += usize::from(inside);
            }}
            let coverage = hits as f64 / (n * n) as f64;
            let source = colors[entry].map(|v| f64::from(v) * coverage);
            for k in 0..4 { color[k] = source[k] + color[k] * (1. - source[3]); }
        }
        color
    }).collect()
}
fn batch(item: &PathItem, level: u32) -> (LevelGeometry, Batch) {
    let geometry = tiles::derive(item, &frame(level));
    let colors = colors(item);
    let mut batch = Batch::default();
    batch.build(&[Layer { geometry: &geometry, base: 0, colors: &colors }], [0, 0], [SIZE; 2]);
    (geometry, batch)
}
fn compare(a: &[[f64; 4]], b: &[[f64; 4]]) -> (f64, f64) {
    let errors: Vec<f64> = a.iter().zip(b).map(|(a, b)| (a[3] - b[3]).abs()).collect();
    (errors.iter().copied().fold(0., f64::max), errors.iter().sum::<f64>() / errors.len() as f64)
}

#[test]
fn binned_coverage_matches_the_exact_reference() {
    let mut failures = Vec::new();
    for level in [0, 1] {
        for (name, item) in scenes() {
            let (geometry, batch) = batch(&item, level);
            let emulated = emulate(&batch, &geometry.words);
            let expected = reference(&item, level);
            let (max, mean) = compare(&emulated, &expected);
            let mut worst: Vec<(f64, u32)> = emulated.iter().zip(&expected).enumerate().map(|(i, (a, b))| ((a[3] - b[3]).abs(), i as u32)).collect();
            worst.sort_by(|a, b| b.0.total_cmp(&a.0));
            eprintln!("{name} level {level} worst: {:?}", worst[..4].iter().map(|(e, i)| (format!("{e:.3}"), i % SIZE, i / SIZE, format!("{:.3}/{:.3}", emulated[*i as usize][3], expected[*i as usize][3]))).collect::<Vec<_>>());
            eprintln!("{name} level {level}: max {max:.4} mean {mean:.5} tiles {} commands {}", batch.tile_count(), batch.command_count());
            if !(mean < 0.004 && max < 0.35) { failures.push(format!("{name} level {level}: max {max} mean {mean}")); }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn gpu_kernel_matches_its_emulation() {
    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all(kernel.pipelines())).unwrap();
    let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
    let mut pool = Pool::new(64 << 20);
    let mut arena = super::Arena::default();
    for (name, item) in scenes() {
        let geometry = Arc::new(tiles::derive(&item, &frame(0)));
        let base = pool.allocate(&geometry).unwrap();
        let colors = colors(&item);
        let mut batch = Batch::default();
        batch.build(&[Layer { geometry: &geometry, base, colors: &colors }], [0, 0], [SIZE; 2]);
        let output = crate::test_support::page_texture(&r, wgpu::TextureFormat::Rgba32Float);
        let view = output.create_view(&Default::default());
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        let gpu = crate::test_support::float_pixels(&r, &output);
        let mut words = vec![0u32; base as usize];
        words.extend_from_slice(&geometry.words);
        let expected = emulate(&batch, &words);
        let max = gpu.iter().zip(&expected).flat_map(|(a, b)| (0..4).map(move |k| (f64::from(a[k]) - b[k]).abs())).fold(0., f64::max);
        eprintln!("{name}: gpu vs emulation max {max:.6}");
        assert!(max < 2e-3, "{name}: {max}");
        assert!(gpu.iter().zip(&expected).all(|(a, b)| b[3] > 1e-6 || a[3] == 0.), "{name} leaves paint where the shape has none");
    }
}

#[test]
fn a_shape_on_a_tile_edge_left_of_the_window_keeps_its_rows() {
    let corner = |x, y| Anchor::new([x, y], [0.; 2], [0.; 2], AnchorKind::CORNER);
    for left in [-32., -16., 0.] {
        let square = Subpath::new(&[corner(left, 4.), corner(40., 4.), corner(40., 40.), corner(left, 40.)], true);
        let item = path(vec![square], vec![PaintEntry::Fill(Fill { paint: paint([1.; 4]), unknown: None })], FillRule::NonZero);
        let geometry = tiles::derive(&item, &frame(0));
        for column in (left as i32 / 16)..3 {
            for row in 0..3 {
                assert!(geometry.tiles.iter().any(|t| t.tile == [column, row]), "{left}: {column}, {row}");
            }
        }
    }
}

#[test]
fn clipped_fill_and_stroke_stay_inside_their_clip() {
    let corners = |points: &[[f64; 2]], closed| Subpath::new(&points.iter().map(|p| Anchor::corner(*p)).collect::<Vec<_>>(), closed);
    let fill_item = path(
        vec![corners(&[[0., 0.], [2000., 0.], [2000., 2000.], [0., 2000.]], true)],
        vec![PaintEntry::Fill(Fill { paint: paint([0.2, 0.5, 0.8, 1.]), unknown: None })],
        FillRule::NonZero,
    );
    let clip = [64, 64, 128, 128];
    let fill_geom = tiles::derive(&fill_item, &Frame { scale: 16., origin: [0.; 2], transform: Default::default(), clip });
    assert_eq!(fill_geom.tiles.len(), 64 * 64);
    assert!(fill_geom.tiles.iter().all(|t| {
        (clip[0]..clip[2]).contains(&t.tile[0])
            && (clip[1]..clip[3]).contains(&t.tile[1])
            && t.kind == tiles::SOLID
    }));

    let curve = smooth(&[[0., 0.], [1000., 2500.], [2500., 400.], [4000., 3000.]], false);
    let stroke_item = path(vec![curve], vec![round_stroke(4., None)], FillRule::NonZero);
    let clipped = tiles::derive(&stroke_item, &Frame { scale: 16., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 64, 64] });
    assert!(!clipped.tiles.is_empty());
    assert!(clipped.tiles.iter().all(|t| (0..64).contains(&t.tile[0]) && (0..64).contains(&t.tile[1])));
}

#[test]
fn plain_text_plan_range_tiles_and_emulates_placed_letters() {
    use layer_core::authored::{Affine64, text::*};
    use layer_core::package::text_result::{check_result_links, check_result_media, decode_result_independent, encode_result};

    let story = Story::plain(
        "AB",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let square = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [0., 0.],
            segments: vec![
                OutlineSegment::Line([20., 0.]),
                OutlineSegment::Line([20., 30.]),
                OutlineSegment::Line([0., 30.]),
                OutlineSegment::Line([0., 0.]),
            ]
            .into(),
        }]
        .into(),
    };
    let rounded = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [10., 0.],
            segments: vec![
                OutlineSegment::Cubic([18., 0.], [20., 8.], [20., 15.]),
                OutlineSegment::Cubic([20., 22.], [18., 30.], [10., 30.]),
                OutlineSegment::Cubic([2., 30.], [0., 22.], [0., 15.]),
                OutlineSegment::Cubic([0., 8.], [2., 0.], [10., 0.]),
            ]
            .into(),
        }]
        .into(),
    };
    let ink_rgba = [0.8, 0.2, 0.1, 1.];
    let result = TextResult {
        consumed: TextRange { start: 0, len: 2 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            origin: [0., 30.],
            tangent: [1., 0.],
            ascent: 30.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 30.],
            advance: [50., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 30.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 2, caret: [50., 30.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::Native,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: vec![square, rounded].into(),
            instances: vec![
                ResultInstance {
                    outline: 0,
                    transform: Affine64([1., 0., 0., 1., 0., 0.]),
                    cluster: Some(0),
                    glyph: None,
                },
                ResultInstance {
                    outline: 1,
                    transform: Affine64([1., 0., 0., 1., 30., 0.]),
                    cluster: Some(0),
                    glyph: None,
                },
            ]
            .into(),
            ink: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                    paint: paint(ink_rgba),
                    unknown: None,
                })])),
            }]
            .into(),
            silhouette: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let encoded = encode_result(&result);
    let mut state = CheckState::default();
    let decoded = decode_result_independent(&encoded, &mut state).unwrap();
    check_result_links(decoded.full.as_deref().unwrap(), &story, &frame, &mut state);
    check_result_media(&decoded, &[], &[]).unwrap();
    assert!(!state.is_settled());

    let placement = Affine64([1., 0., 0., 1., 40., 50.]);
    let (obj, id) = VectorObject::default().with_text(&story, &frame, &result, &[], placement).unwrap();
    let obj = obj.with_transform(Affine64([1., 0., 0., 1., 20., 10.])).unwrap();
    let plan = obj.draw_plan();
    let entry = plan.item(id).unwrap();
    let f = tiles::Frame {
        scale: 1.,
        origin: [0., 0.],
        transform: obj.transform(),
        clip: [0, 0, 16, 16],
    };
    let geometry = tiles::derive_plan_range(&plan, entry.op_range.clone(), &f);
    assert!(!geometry.tiles.is_empty());
    let mut batch = Batch::default();
    let colors = vec![ink_rgba];
    batch.build(&[Layer { geometry: &geometry, base: 0, colors: &colors }], [0, 0], [SIZE, SIZE]);
    let pixels = emulate(&batch, &geometry.words);
    let px = |x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    assert!((px(70, 75)[0] - 0.8).abs() < 1e-3 && px(70, 75)[3] > 0.99);
    assert!((px(100, 75)[0] - 0.8).abs() < 1e-3 && px(100, 75)[3] > 0.99);
    assert_eq!(px(10, 15)[3], 0.);
    assert_eq!(px(85, 75)[3], 0.);
}

#[test]
fn joined_text_closed_stroke_has_no_interior_seam_and_respects_unequal_w() {
    use layer_core::authored::{Affine64, text::*};

    let story = Story::plain(
        "AB",
        FontDescriptor::new(vec!["Sans".into()]),
        CharStyle::default(),
        ParagraphStyle::default(),
        WritingMode::HorizontalTb,
    )
    .unwrap();
    let frame = Frame::point();
    let rect_outline = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [0., 0.],
            segments: vec![
                OutlineSegment::Line([30., 0.]),
                OutlineSegment::Line([30., 20.]),
                OutlineSegment::Line([0., 20.]),
                OutlineSegment::Line([0., 0.]),
            ]
            .into(),
        }]
        .into(),
    };
    let mirrored_outline = TextOutline {
        rule: FillRule::NonZero,
        contours: vec![OutlineContour {
            start: [0., 0.],
            segments: vec![
                OutlineSegment::Line([0., 20.]),
                OutlineSegment::Line([30., 20.]),
                OutlineSegment::Line([30., 0.]),
                OutlineSegment::Line([0., 0.]),
            ]
            .into(),
        }]
        .into(),
    };
    let mut s = Stroke::new(paint([0.9, 0.1, 0.1, 1.]), 6.);
    s.join = Join::Miter;
    s.miter_limit = 4.;
    let result = TextResult {
        consumed: TextRange { start: 0, len: 2 },
        faces: vec![ActualFace {
            descriptor: story.fonts[0].clone(),
            axes: Box::default(),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]
        .into(),
        fragments: vec![ResultFragment {
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            origin: [0., 20.],
            tangent: [1., 0.],
            ascent: 20.,
            descent: 0.,
            row: 0,
            region: 0,
        }]
        .into(),
        clusters: vec![ResultCluster {
            fragment: 0,
            source: ResultRef { base: TextRange { start: 0, len: 2 }, aux: None },
            primary_face: Some(0),
            bidi_level: 0,
            origin: [0., 20.],
            advance: [50., 0.],
            stops: vec![
                CaretStop { offset: 0, caret: [0., 20.], affinity: CaretAffinity::Downstream },
                CaretStop { offset: 2, caret: [50., 20.], affinity: CaretAffinity::Upstream },
            ]
            .into(),
        }]
        .into(),
        playback: TextPlayback {
            stamp: ResultStamp {
                mode: ResultMode::Native,
                composer: "test".into(),
                shaper: "test".into(),
                unicode: "15.1".into(),
                data_hash: None,
            },
            outlines: vec![rect_outline, mirrored_outline].into(),
            instances: vec![
                ResultInstance {
                    outline: 0,
                    transform: Affine64([1., 0., 0., 1., 0., 0.]),
                    cluster: Some(0),
                    glyph: None,
                },
                ResultInstance {
                    outline: 1,
                    transform: Affine64([1., 0., 0., 1., 20., 0.]),
                    cluster: Some(0),
                    glyph: None,
                },
            ]
            .into(),
            ink: vec![ResultDraw::Shape {
                coverage: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
                paints: Arc::new(Style::new(vec![PaintEntry::Stroke(s)])),
            }]
            .into(),
            silhouette: vec![CoverageRef::Instance(0), CoverageRef::Instance(1)].into(),
        },
        fit: 1.,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let (obj, id) = VectorObject::default()
        .with_text(&story, &frame, &result, &[], Affine64([1., 0., 0., 1., 10., 40.]))
        .unwrap();
    let obj = obj.with_transform(Affine64([2., 0., 0., 1., 10., 10.])).unwrap();
    let plan = obj.draw_plan();
    let entry = plan.item(id).unwrap();
    let f = tiles::Frame {
        scale: 1.,
        origin: [0., 0.],
        transform: obj.transform(),
        clip: [0, 0, 16, 16],
    };
    let geometry = tiles::derive_plan_range(&plan, entry.op_range.clone(), &f);
    let mut batch = Batch::default();
    let colors = vec![[0.9, 0.1, 0.1, 1.]];
    batch.build(&[Layer { geometry: &geometry, base: 0, colors: &colors }], [0, 0], [SIZE, SIZE]);
    let pixels = emulate(&batch, &geometry.words);
    let px = |x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    assert_eq!(px(70, 60)[3], 0., "overlap zone interior must have no seam");
    assert_eq!(px(90, 60)[3], 0., "joined interior stays clear inside stroke band");
    let left_band = (20..40).filter(|&x| px(x, 60)[3] > 0.5).count();
    let top_band = (40..60).filter(|&y| px(80, y)[3] > 0.5).count();
    assert!((11..=13).contains(&left_band), "2x horizontal W stretches 6px stroke to ~12px, got {left_band}");
    assert!((5..=7).contains(&top_band), "1x vertical W keeps 6px stroke at ~6px, got {top_band}");
}

#[test]
fn groups_and_cuts_keep_their_pixels_out_of_memory_shared_by_a_tile() {
    let module = naga::front::wgsl::parse_str(include_str!("coverage.wgsl")).unwrap();
    let shared: Vec<_> = module.global_variables.iter().filter(|(_, v)| v.space == naga::AddressSpace::WorkGroup).filter_map(|(_, v)| v.name.as_deref()).collect();
    assert!(shared.is_empty(), "an A10X iPad cannot build this shader with {shared:?} shared by a tile, and Mali tablets draw gradients and cuts three times slower");
}

#[test]
fn rich_isolation_aa_cuts_deep_spill_and_split_dispatches_match_exact() {
    use layer_core::authored::text::*;

    let rect_geo = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let pts = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(Anchor::corner);
        Arc::new(PathGeometry::new(vec![Subpath::new(&pts, true)]).unwrap())
    };
    let fill_entry = |rgba: [f32; 4]| {
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint(rgba), unknown: None })]))
    };
    let premul = |rgba: [f32; 4]| [rgba[0] * rgba[3], rgba[1] * rgba[3], rgba[2] * rgba[3], rgba[3]];

    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(true)])).unwrap();

    let run_gpu = |layers: &[(&LevelGeometry, &[[f32; 4]])], limits: Option<(u32, u32)>| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(64 << 20);
        let mut bases = Vec::with_capacity(layers.len());
        for (geo, _) in layers {
            bases.push(pool.allocate(&Arc::new((*geo).clone())).unwrap());
        }
        let batch_layers: Vec<Layer> = layers
            .iter()
            .zip(&bases)
            .map(|((geo, cols), &base)| Layer { geometry: geo, base, colors: cols })
            .collect();
        let mut batch = Batch::default();
        batch.build(&batch_layers, [0, 0], [64, 64]);
        let (output, view) = crate::create_color_target(&r.device, [64, 64], "rich vector test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        match limits {
            Some((max_cmds, max_spill)) => {
                kernel.encode_rich_with_limits(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view, max_cmds, max_spill).unwrap();
            }
            None => {
                kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
            }
        }
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };

    let bg = Record::Path(PathItem::new(ItemId(10), rect_geo(0., 0., 64., 64.), fill_entry([0., 0., 1., 1.])));
    let mut g_iso = GroupItem::new(ItemId(1));
    g_iso.opacity = 0.5;
    let c_a = Record::Path(PathItem::new(ItemId(2), rect_geo(0., 0., 32., 32.), fill_entry([1., 0., 0., 0.5])));
    let c_b = Record::Path(PathItem::new(ItemId(3), rect_geo(16., 0., 48., 32.), fill_entry([1., 0., 0., 0.5])));
    let obj_iso = VectorObject::from_records(vec![Record::Group(g_iso), c_b, c_a, Record::End]);
    let plan_iso = obj_iso.draw_plan();
    let f64_frame = tiles::Frame { scale: 1., origin: [0., 0.], transform: Default::default(), clip: [0, 0, 4, 4] };
    let geo_iso = tiles::derive_plan_range(&plan_iso, plan_iso.item(ItemId(1)).unwrap().op_range.clone(), &f64_frame);
    let cols_iso = [premul([1., 0., 0., 0.5]), premul([1., 0., 0., 0.5])];
    let px_iso = run_gpu(&[(&geo_iso, &cols_iso)], None);
    let single = px_iso[8 * 64 + 8];
    let overlap = px_iso[8 * 64 + 24];
    assert!((single[3] - 0.25).abs() < 1e-3, "isolated single child alpha 0.25, got {single:?}");
    assert!((overlap[3] - 0.375).abs() < 1e-3, "isolated overlapping 0.5 children under 0.5 group must be 0.375, got {overlap:?}");

    let mut g_opaque = GroupItem::new(ItemId(11));
    g_opaque.opacity = 0.5;
    let opaque_kid = Record::Path(PathItem::new(ItemId(12), rect_geo(0., 0., 64., 64.), fill_entry([1., 0., 0., 1.])));
    let obj_floor = VectorObject::from_records(vec![Record::Group(g_opaque), opaque_kid, Record::End, bg]);
    let plan_floor = obj_floor.draw_plan();
    let geo_bg = tiles::derive_plan_range(&plan_floor, plan_floor.item(ItemId(10)).unwrap().op_range.clone(), &f64_frame);
    let geo_fg = tiles::derive_plan_range(&plan_floor, plan_floor.item(ItemId(11)).unwrap().op_range.clone(), &f64_frame);
    let px_floor = run_gpu(&[(&geo_bg, &[premul([0., 0., 1., 1.])]), (&geo_fg, &[premul([1., 0., 0., 1.])])], None);
    let blended = px_floor[8 * 64 + 8];
    assert!((blended[0] - 0.5).abs() < 1e-3 && (blended[2] - 0.5).abs() < 1e-3, "scoped opaque child must not wipe root background: {blended:?}");

    let mut p_same = PathItem::new(ItemId(1), rect_geo(0., 0., 8.5, 16.), fill_entry([1., 0., 0., 1.]));
    p_same.clip = Some(Arc::new(((*rect_geo(0., 0., 8.5, 16.)).clone(), FillRule::NonZero)));
    let obj_same = VectorObject::from_records(vec![Record::Path(p_same)]);
    let plan_same = obj_same.draw_plan();
    let geo_same = tiles::derive_plan_range(&plan_same, plan_same.item(ItemId(1)).unwrap().op_range.clone(), &f64_frame);
    let px_same = run_gpu(&[(&geo_same, &[premul([1., 0., 0., 1.])])], None);
    let edge_same = px_same[4 * 64 + 8];
    assert!((edge_same[3] - 0.5).abs() < 0.02, "identical half-pixel cut edge must stay 0.5, not 0.25: {edge_same:?}");
    assert_eq!(px_same[4 * 64 + 32][3], 0., "clipped-out tile stays clear");

    let mut p_comp = PathItem::new(ItemId(1), rect_geo(0., 0., 8.5, 16.), fill_entry([1., 0., 0., 1.]));
    p_comp.clip = Some(Arc::new(((*rect_geo(8.5, 0., 16., 16.)).clone(), FillRule::NonZero)));
    let obj_comp = VectorObject::from_records(vec![Record::Path(p_comp)]);
    let plan_comp = obj_comp.draw_plan();
    let geo_comp = tiles::derive_plan_range(&plan_comp, plan_comp.item(ItemId(1)).unwrap().op_range.clone(), &f64_frame);
    let px_comp = run_gpu(&[(&geo_comp, &[premul([1., 0., 0., 1.])])], None);
    assert!(px_comp[4 * 64 + 8][3] < 0.02, "complementary half-pixel cut edge must be 0: {:?}", px_comp[4 * 64 + 8]);

    for depth in [3usize, 4, 64, 128] {
        let mut tiles_vec = Vec::with_capacity(depth * 2 + 1);
        for _ in 0..depth {
            tiles_vec.push(tiles::ItemTile { tile: [0, 0], entry: 0, kind: tiles::BEGIN, backdrop: 0, start: 0, count: 0 });
        }
        tiles_vec.push(tiles::ItemTile { tile: [0, 0], entry: 0, kind: tiles::SOLID, backdrop: 1, start: 0, count: 0 });
        let op_bits = 0.99f32.to_bits();
        for _ in 0..depth {
            tiles_vec.push(tiles::ItemTile { tile: [0, 0], entry: op_bits, kind: tiles::END, backdrop: 0, start: 0, count: 0 });
        }
        let geo_deep = LevelGeometry { tiles: tiles_vec, has_rich: true, ..Default::default() };
        let px_deep = run_gpu(&[(&geo_deep, &[premul([0., 1., 0., 1.])])], None);
        let expected = 0.99f32.powi(depth as i32);
        let got = px_deep[4 * 64 + 4];
        assert!((got[3] - expected).abs() < 2e-3, "depth {depth}: expected alpha {expected}, got {got:?}");
        if depth == 64 {
            let px_split = run_gpu(&[(&geo_deep, &[premul([0., 1., 0., 1.])])], Some((32, 32 * 1024)));
            assert!((px_split[4 * 64 + 4][3] - got[3]).abs() < 1e-4, "split dispatch must match unsplit at depth 64: {:?} vs {:?}", px_split[4 * 64 + 4], got);
        }
    }

    let mut multi_tiles = Vec::new();
    for ty in 0..4i32 {
        for tx in 0..4i32 {
            for _ in 0..6 {
                multi_tiles.push(tiles::ItemTile { tile: [tx, ty], entry: 0, kind: tiles::BEGIN, backdrop: 0, start: 0, count: 0 });
            }
            multi_tiles.push(tiles::ItemTile { tile: [tx, ty], entry: 0, kind: tiles::SOLID, backdrop: 1, start: 0, count: 0 });
            let op_bits = 0.9f32.to_bits();
            for _ in 0..6 {
                multi_tiles.push(tiles::ItemTile { tile: [tx, ty], entry: op_bits, kind: tiles::END, backdrop: 0, start: 0, count: 0 });
            }
        }
    }
    let geo_slab = LevelGeometry { tiles: multi_tiles, has_rich: true, ..Default::default() };
    let px_full = run_gpu(&[(&geo_slab, &[premul([0.2, 0.8, 0.4, 1.])])], None);
    let px_slab = run_gpu(&[(&geo_slab, &[premul([0.2, 0.8, 0.4, 1.])])], Some((4096, 2048)));
    assert!(crate::test_support::max_error(&px_full, &px_slab) < 1e-5, "forced spill slab splitting must match unsplit");
}

#[cfg(target_os = "linux")]
#[test]
fn plain_colors_inside_a_cut_finish_beside_negative_colors_and_gradient_records() {
    use layer_core::authored::text::*;
    use std::time::{Duration, Instant};
    const CHILD: &str = "CAPY_CUT_COLOR_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "vector::tests::plain_colors_inside_a_cut_finish_beside_negative_colors_and_gradient_records", "--test-threads=1"])
            .envs([(CHILD, "1"), ("LAYER_TEST_SOFTWARE_GPU", "1"), ("WGPU_ADAPTER_NAME", "llvmpipe")])
            .env_remove("LAYER_GPU_INDEX").stdout(std::process::Stdio::null()).spawn().unwrap();
        let limit = Instant::now() + Duration::from_secs(60);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > limit {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("a plain color inside a cut kept the shader running");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(child.wait().unwrap().success());
        return;
    }
    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert_eq!(r.adapter.get_info().device_type, wgpu::DeviceType::Cpu);
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(true)])).unwrap();
    let rect = |x1: f64| PathGeometry::new(vec![Subpath::new(&[[0., 8.], [x1, 8.], [x1, 40.], [0., 40.]].map(Anchor::corner), true)]).unwrap();
    let fill = |paint: Paint| PaintEntry::Fill(Fill { paint, unknown: None });
    let plain = |space, rgba| Paint::color(RgbColor::new(space, rgba).unwrap());
    let white = || fill(plain(RgbSpace::Srgb, [1.; 4]));
    let stops = [0., 1.].map(|at| (at, RgbColor::new(RgbSpace::Srgb, [at as f32, 0., 0., 1.]).unwrap()));
    let gradient = Gradient { kind: GradientKind::Linear { start: [0.; 2], end: [1., 0.] }, box_mode: GradientBox::Item, spread: GradientSpread::Pad,
        mix: GradientMix::Linear, transform: Default::default(), stops: stops.into() };
    for (case, below) in [
        ("gradient", vec![fill(Paint::Gradient { gradient: Arc::new(gradient), unknown: None })]),
        ("wide color", vec![white(), white(), fill(plain(RgbSpace::DisplayP3, [1., 0., 0., 1.]))]),
    ] {
        let mut item = PathItem::new(ItemId(1), Arc::new(rect(32.)), Arc::new(Style::new([vec![white()], below].concat())));
        item.clip = Some(Arc::new((rect(24.5), FillRule::NonZero)));
        let colors: Vec<_> = item.style.entries.iter().map(|entry| match entry {
            PaintEntry::Fill(fill) => fill.paint.rgb().map_or([0.; 4], |color| color.linear_in(RgbSpace::Srgb).unwrap()),
            _ => unreachable!(),
        }).collect();
        let plan = VectorObject::from_records(vec![Record::Path(item)]).draw_plan();
        let geometry = Arc::new(tiles::derive_plan_range(&plan, plan.item(ItemId(1)).unwrap().op_range.clone(), &tiles::Frame { clip: [0, 0, 4, 4], ..frame(0) }));
        let mut pool = Pool::new(1 << 20);
        let base = pool.allocate(&geometry).unwrap();
        let mut batch = Batch::default();
        batch.build(&[Layer { geometry: &geometry, base, colors: &colors }], [0, 0], [64, 64]);
        let (output, view) = crate::create_color_target(&r.device, [64, 64], "cut colors");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut Arena::default(), &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        let pixels = crate::test_support::float_pixels(&r, &output);
        assert!((pixels[36 * 64 + 24][3] - 0.5).abs() < 0.02, "{case}: {:?}", pixels[36 * 64 + 24]);
    }
}

#[test]
fn direct_vector_ink_covers_blending_spaces_straights_outlines_jumps_and_crossings() {
    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(true)])).unwrap();

    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let corners = |pts: &[[f64; 2]], closed| Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed);
    let ink_entry = |space: RgbSpace, base: [f32; 4], width: f64, cap: Cap, join: Join, profile: Option<WidthProfile>, stops: Vec<InkStop>| {
        let mut st = Stroke::new(Paint::color(RgbColor::new(space, base).unwrap()), width);
        st.cap = cap;
        st.join = join;
        st.profile = profile.map(Arc::new);
        st.ink_profile = Some(Arc::new(InkProfile::new(stops).unwrap()));
        PaintEntry::Stroke(st)
    };
    let render = |layers: &[(&LevelGeometry, &[[f32; 4]])], origin: [i64; 2], size: [u32; 2], palette: (RgbSpace, layer_core::BlendSpace), pad_words: u32, limits: Option<(u32, u32)>| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(64 << 20);
        if pad_words > 0 {
            let dummy = Arc::new(LevelGeometry { words: vec![0xdead_beef; pad_words as usize], ..Default::default() });
            pool.allocate(&dummy).unwrap();
        }
        let bases: Vec<u32> = layers.iter().map(|(g, _)| pool.allocate(&Arc::new((*g).clone())).unwrap()).collect();
        if pad_words > 0 { assert!(bases.iter().all(|&b| b >= pad_words)); }
        let bl: Vec<Layer> = layers.iter().zip(&bases).map(|((g, c), &base)| Layer { geometry: g, base, colors: c }).collect();
        let mut batch = Batch::default();
        batch.set_palette(palette);
        batch.build(&bl, origin, size);
        let (output, view) = crate::create_color_target(&r.device, size, "vector ink test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        match limits {
            Some((mc, ms)) => kernel.encode_rich_with_limits(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view, mc, ms).unwrap(),
            None => kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap(),
        }
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };
    let lin_srgb = (RgbSpace::Srgb, layer_core::BlendSpace::Linear);
    let near = |a: [f32; 4], b: [f32; 4], tol: f32, msg: &str| {
        for i in 0..4 { assert!((a[i] - b[i]).abs() <= tol, "{msg}: got {a:?} expected {b:?}"); }
    };

    let solid_path = path(
        vec![corners(&[[139.5, 112.5], [299.5, 112.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 64., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(0, 1., [0., 0., 1., 0.5], 0.),
        ])],
        FillRule::NonZero,
    );
    let off_origin = [112i64, 80i64];
    let solid_geo = tiles::derive(&solid_path, &Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 32, 32] });
    assert!(solid_geo.has_rich && solid_geo.tiles.iter().any(|t| t.kind == (tiles::SOLID | tiles::INK_PAINT) && t.count == 0));
    let px_solid = render(&[(&solid_geo, &[[1., 0., 0., 1.]])], off_origin, [224, 96], lin_srgb, 137, None);
    let px_solid_split = render(&[(&solid_geo, &[[1., 0., 0., 1.]])], off_origin, [224, 96], lin_srgb, 137, Some((32, 4096)));
    assert!(crate::test_support::max_error(&px_solid, &px_solid_split) < 1e-5, "split dispatch matches unsplit");
    let mid_px = px_solid[(112 - 80) * 224 + (219 - 112)];
    near(mid_px, [0.1875, 0., 0.1875, 0.375], 2e-3, "red->blue a:1->0.5 flow:1->0 halfway");

    let seam_path = path(
        vec![corners(&[[20.5, 20.5], [100.5, 20.5], [100.5, 100.5], [20.5, 100.5]], true)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 12., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(3, 0., [0., 1., 0., 1.], 1.),
            s(3, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let seam_geo = tiles::derive(&seam_path, &Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 16, 16] });
    let px_seam = render(&[(&seam_geo, &[[1., 0., 0., 1.]])], [0, 0], [128, 128], lin_srgb, 0, None);
    near(px_seam[60 * 128 + 20], [0., 0.5, 0.5, 1.], 2e-2, "closed seam midpoint");

    let bg_path = path(vec![corners(&[[0., 0.], [200., 0.], [200., 80.], [0., 80.]], true)], vec![PaintEntry::Fill(Fill { paint: paint([0., 0.8, 0., 1.]), unknown: None })], FillRule::NonZero);
    let trans_path = path(
        vec![corners(&[[19.5, 40.5], [179.5, 40.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [0., 0., 0., 0.], 16., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 0.),
            s(0, 1., [0., 0., 1., 0.], 1.),
        ])],
        FillRule::NonZero,
    );
    let f200 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 16, 8] };
    let bg_geo = tiles::derive(&bg_path, &f200);
    let trans_geo = tiles::derive(&trans_path, &f200);
    let px_trans = render(&[(&bg_geo, &[[0., 0.8, 0., 1.]]), (&trans_geo, &[[0.; 4]])], [0, 0], [200, 80], lin_srgb, 0, None);
    near(px_trans[40 * 200 + 19], [0., 0.8, 0., 1.], 1e-3, "transparent start over paint");
    near(px_trans[40 * 200 + 179], [0., 0.8, 0., 1.], 1e-3, "transparent end over paint");
    near(px_trans[40 * 200 + 99], [0.125, 0.6, 0.125, 1.], 2e-3, "middle peak over paint");

    let p3_path = path(
        vec![corners(&[[19.5, 40.5], [179.5, 40.5]], false)],
        vec![ink_entry(RgbSpace::DisplayP3, [1., 0., 0., 1.], 16., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(0, 1., [0., 1., 0., 0.5], 0.5),
        ])],
        FillRule::NonZero,
    );
    let p3_geo = tiles::derive(&p3_path, &f200);
    for blend in [layer_core::BlendSpace::Linear, layer_core::BlendSpace::Perceptual] {
        let px_p3 = render(&[(&p3_geo, &[[1., 0., 0., 1.]])], [0, 0], [200, 80], (RgbSpace::Srgb, blend), 0, None);
        let m = RgbSpace::DisplayP3.linear_transform(RgbSpace::Srgb);
        let lin_rgb = [0.5_f64, 0.5, 0.];
        let conv = [
            (m[0][0] * lin_rgb[0] + m[0][1] * lin_rgb[1]) as f32,
            (m[1][0] * lin_rgb[0] + m[1][1] * lin_rgb[1]) as f32,
            (m[2][0] * lin_rgb[0] + m[2][1] * lin_rgb[1]) as f32,
        ];
        let a = 0.75_f32 * 0.75;
        let expected = blend.composite(RgbSpace::Srgb, [conv[0] * a, conv[1] * a, conv[2] * a, a]);
        near(px_p3[40 * 200 + 99], expected, 3e-3, "P3 into sRGB");
    }

    let plain_after = path(
        vec![corners(&[[19.5, 24.5], [179.5, 24.5]], false)],
        vec![
            ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 20., Cap::Round, Join::Round, None, vec![
                s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [0., 0., 1., 1.], 1.),
            ]),
            stroke(6., Cap::Round, Join::Round, None),
        ],
        FillRule::NonZero,
    );
    let pa_geo = tiles::derive(&plain_after, &f200);
    let pa_cols = [[1., 0., 0., 1.], [0.1, 0.2, 0.9, 1.]];
    let px_pa = render(&[(&pa_geo, &pa_cols)], [0, 0], [200, 80], lin_srgb, 33, None);
    near(px_pa[24 * 200 + 40], [0.1, 0.2, 0.9, 1.], 1e-3, "plain paint after ink keeps its palette slot");
    near(px_pa[30 * 200 + 19], [1., 0., 0., 1.], 1e-3, "ink paint beneath plain stroke still renders");

    let straight_stops = vec![s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [0., 0., 1., 1.], 1.)];
    let width_split = WidthProfile::new(vec![WidthKnot::new(0, 0., 0.5, 0.5), WidthKnot::new(0, 0.4, 1., 1.), WidthKnot::new(0, 1., 0.5, 0.5)]).unwrap();
    for (label, prof) in [("plain straight", None), ("width-split straight", Some(width_split))] {
        let p = path(
            vec![corners(&[[19.5, 40.5], [179.5, 40.5]], false)],
            vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 16., Cap::Round, Join::Round, prof, straight_stops.clone())],
            FillRule::NonZero,
        );
        let g = tiles::derive(&p, &f200);
        let px = render(&[(&g, &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
        near(px[40 * 200 + 44], [0.75, 0., 0.25, 1.], 2e-3, label);
    }

    let rev_path = path(
        vec![corners(&[[179.5, 40.5], [19.5, 40.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 16., Cap::Round, Join::Round, None, straight_stops.clone())],
        FillRule::NonZero,
    );
    let px_rev = render(&[(&tiles::derive(&rev_path, &f200), &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
    near(px_rev[40 * 200 + 154], [0.75, 0., 0.25, 1.], 2e-3, "reversed straight t=0.25 at 15.625%");

    let unequal = path(
        vec![corners(&[[20.5, 24.5], [160.5, 24.5]], false), corners(&[[20.5, 36.5], [160.5, 36.5]], false)],
        vec![ink_entry(
            RgbSpace::Srgb, [1., 0., 0., 1.], 32., Cap::Round, Join::Round,
            Some(WidthProfile::new(vec![WidthKnot::new(0, 0., 1., 1.), WidthKnot::new(0, 1., 1., 1.), WidthKnot::new(1, 0., 0.125, 0.125), WidthKnot::new(1, 1., 0.125, 0.125)]).unwrap()),
            vec![s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [1., 0., 0., 1.], 1.), s(1, 0., [0., 0., 1., 1.], 1.), s(1, 1., [0., 0., 1., 1.], 1.)],
        )],
        FillRule::NonZero,
    );
    let px_uneq = render(&[(&tiles::derive(&unequal, &f200), &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
    near(px_uneq[32 * 200 + 90], [1., 0., 0., 1.], 1e-3, "wide arm wins outside thin arm radius");
    near(px_uneq[36 * 200 + 90], [0., 0., 1., 1.], 1e-3, "thin arm wins on its own centerline");

    let miter = path(
        vec![corners(&[[20.5, 70.5], [90.5, 40.5], [20.5, 10.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 14., Cap::Butt, Join::Miter, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(0, 1., [0., 1., 0., 1.], 1.),
            s(1, 0., [0., 1., 0., 1.], 1.),
            s(1, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_miter = render(&[(&tiles::derive(&miter, &f200), &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
    assert!(px_miter[40 * 200 + 104][1] > 0.8 && px_miter[40 * 200 + 104][3] > 0.8, "miter tip gets corner ink via fallback: {:?}", px_miter[40 * 200 + 104]);

    let sparse = path(
        vec![corners(&[[20.5, 40.5], [70.5, 40.5], [120.5, 40.5], [170.5, 40.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 12., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(2, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_sparse = render(&[(&tiles::derive(&sparse, &f200), &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
    near(px_sparse[40 * 200 + 95], [0.5, 0., 0.5, 1.], 2e-2, "sparse ramp interpolates segment 1");

    for (cap, expect_dot) in [(Cap::Round, true), (Cap::Square, true), (Cap::Butt, false)] {
        let dot_and_line = path(
            vec![corners(&[[24.5, 40.5]], false), corners(&[[60.5, 40.5], [160.5, 40.5]], false)],
            vec![ink_entry(RgbSpace::Srgb, [0., 1., 0., 1.], 16., cap, Join::Round, None, vec![
                s(0, 0., [1., 0., 0., 1.], 1.),
                s(0, 1., [0., 0., 1., 1.], 1.),
            ])],
            FillRule::NonZero,
        );
        let px_dot = render(&[(&tiles::derive(&dot_and_line, &f200), &[[0., 1., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
        if expect_dot { near(px_dot[40 * 200 + 24], [0., 1., 0., 1.], 1e-3, "open dot uses base color at unit flow"); }
        else { near(px_dot[40 * 200 + 24], [0.; 4], 1e-3, "Butt omits open dot"); }
        near(px_dot[40 * 200 + 62], [1., 0., 0., 1.], 0.1, "open dot consumes no segment");
        near(px_dot[40 * 200 + 158], [0., 0., 1., 1.], 0.1, "line ends blue");
    }

    let jump = path(
        vec![corners(&[[20.5, 40.5], [100.5, 40.5], [180.5, 40.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 1.], 16., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 1.], 1.),
            s(0, 0.5, [1., 0., 0., 1.], 1.),
            s(0, 0.5_f32.next_up(), [0., 1., 0., 1.], 1.),
            s(0, 1., [0., 1., 0., 1.], 1.),
            s(1, 0., [0., 0., 1., 1.], 1.),
            s(1, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_jump = render(&[(&tiles::derive(&jump, &f200), &[[1., 0., 0., 1.]])], [0, 0], [200, 80], lin_srgb, 0, None);
    near(px_jump[40 * 200 + 58], [1., 0., 0., 1.], 1e-3, "before close-stop jump is red");
    near(px_jump[40 * 200 + 63], [0., 1., 0., 1.], 1e-3, "after close-stop jump is green");
    near(px_jump[40 * 200 + 98], [0., 1., 0., 1.], 1e-3, "before join jump is green");
    near(px_jump[40 * 200 + 103], [0., 0., 1., 1.], 1e-3, "after join jump is blue");

    let cross = path(
        vec![corners(&[[8.5, 32.25], [56.5, 32.25]], false), corners(&[[32.5, 8.5], [32.5, 56.5]], false)],
        vec![ink_entry(RgbSpace::Srgb, [1., 0., 0., 0.5], 16., Cap::Round, Join::Round, None, vec![
            s(0, 0., [1., 0., 0., 0.5], 1.), s(0, 1., [1., 0., 0., 0.5], 1.),
            s(1, 0., [0., 0., 1., 0.5], 1.), s(1, 1., [0., 0., 1., 0.5], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_cross = render(&[(&tiles::derive(&cross, &Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 4, 4] }), &[[0.5, 0., 0., 0.5]])], [0, 0], [64, 64], lin_srgb, 0, None);
    near(px_cross[32 * 64 + 32], [0., 0., 0.5, 0.5], 1e-3, "quarter-pixel closer blue arm at full coverage keeps half alpha");
    near(px_cross[32 * 64 + 28], [0.5, 0., 0., 0.5], 1e-3, "overlapping red arm at full coverage keeps half alpha");
}

#[test]
fn direct_vector_ink_compact_stops_open_caps_and_paint_order() {
    use layer_core::authored::text::{Gradient, GradientBox, GradientKind, GradientMix, GradientSpread};
    use layer_core::authored::vector::{InkProfile, InkStop};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::BlendSpace;

    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(true)])).unwrap();

    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let corners = |pts: &[[f64; 2]], closed| Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed);
    let ink_entry = |rgba: [f32; 4], width: f64, cap: Cap, join: Join, stops: Vec<InkStop>| {
        let mut st = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, rgba).unwrap()), width);
        st.cap = cap;
        st.join = join;
        st.ink_profile = Some(Arc::new(InkProfile::new(stops).unwrap()));
        PaintEntry::Stroke(st)
    };
    let render_with_pool = |g: &LevelGeometry, cols: &[[f32; 4]], size: [u32; 2], pool_bytes: u64| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(pool_bytes);
        let base = pool.allocate(&Arc::new(g.clone())).expect("fits in pool");
        let mut batch = Batch::default();
        batch.set_ink_palette((RgbSpace::Srgb, BlendSpace::Linear));
        batch.build(&[Layer { geometry: g, base, colors: cols }], [0, 0], size);
        let (output, view) = crate::create_color_target(&r.device, size, "ink fix test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };
    let near = |got: [f32; 4], want: [f32; 4], tol: f32, msg: &str| {
        for i in 0..4 { assert!((got[i] - want[i]).abs() <= tol, "{msg}[{i}]: got {got:?}, want {want:?}"); }
    };

    let f_wide = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 14, 9] };
    let alt_stops = |n: usize| -> Vec<InkStop> {
        (0..=n).map(|i| s(0, i as f32 / n as f32, if i % 2 == 0 { [1., 0., 0., 1.] } else { [0., 0., 1., 1.] }, 1.)).collect()
    };
    let wide = |stops: Vec<InkStop>| path(
        vec![corners(&[[20.5, 64.5], [180.5, 64.5]], false)],
        vec![ink_entry([1., 0., 0., 1.], 96., Cap::Round, Join::Round, stops)],
        FillRule::NonZero,
    );
    let g16 = tiles::derive(&wide(alt_stops(16)), &f_wide);
    let g510 = tiles::derive(&wide(alt_stops(510)), &f_wide);
    assert_eq!(g510.words.len() - g16.words.len(), (510 - 16) * 6, "words grow with stops alone, not tiles * stops");
    assert!(g510.tiles.iter().any(|t| (t.kind & 15) == tiles::SOLID && tiles::is_ink_paint(t.kind)));
    let px_many = render_with_pool(&g510, &[[1., 0., 0., 1.]], [200, 128], 64 << 10);
    near(px_many[64 * 200 + 20], [1., 0., 0., 1.], 1e-3, "510-stop line starts red in 64 KiB pool");
    near(px_many[64 * 200 + 100], [0., 0., 1., 1.], 1e-3, "510-stop line midpoint stop 255 is blue");
    near(px_many[64 * 200 + 180], [1., 0., 0., 1.], 1e-3, "510-stop line ends red in 64 KiB pool");

    let pts16: Vec<[f64; 2]> = (0..=16).map(|i| [20.5 + i as f64 * 10., 64.5]).collect();
    let multi = path(
        vec![corners(&pts16, false)],
        vec![ink_entry([1., 0., 0., 1.], 96., Cap::Round, Join::Round, vec![s(0, 0., [1., 0., 0., 1.], 1.), s(15, 1., [0., 0., 1., 1.], 1.)])],
        FillRule::NonZero,
    );
    let g_multi = tiles::derive(&multi, &f_wide);
    assert!(g_multi.tiles.iter().all(|t| !tiles::is_ink_paint(t.kind) || g_multi.words[t.start as usize + 2] == 1), "consecutive segments collapse to one run per tile");

    let f80 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 5, 5] };
    for red_flow in [1.0f32, 0.0] {
        for (label, red_pts, blue_seg) in [
            ("single butt", vec![[8.5, 32.5], [32.5, 32.5]], 1u32),
            ("short last butt", vec![[8.5, 32.5], [31.5, 32.5], [32.5, 32.5]], 2),
            ("duplicate last butt", vec![[8.5, 32.5], [32.5, 32.5], [32.5, 32.5]], 2),
        ] {
            let mut stops = vec![s(0, 0., [1., 0., 0., 1.], red_flow), s(blue_seg - 1, 1., [1., 0., 0., 1.], red_flow)];
            stops.extend([s(blue_seg, 0., [0., 0., 1., 1.], 1.), s(blue_seg, 1., [0., 0., 1., 1.], 1.)]);
            let butt = path(
                vec![corners(&red_pts, false), corners(&[[8.5, 38.5], [64.5, 38.5]], false)],
                vec![ink_entry([1., 0., 0., 1.], 20., Cap::Butt, Join::Round, stops)],
                FillRule::NonZero,
            );
            let px_butt = render_with_pool(&tiles::derive(&butt, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
            near(px_butt[32 * 80 + 34], [0., 0., 1., 1.], 1e-3, label);
            near(px_butt[32 * 80 + 20], [red_flow, 0., 0., red_flow], 1e-3, label);
        }
    }

    let curved_end = Subpath::new(&[
        Anchor::new([8.5, 32.5], [0., 0.], [8., -6.], layer_core::authored::vector::AnchorKind::CORNER),
        Anchor::new([32.5, 32.5], [-8., 0.], [0., 0.], layer_core::authored::vector::AnchorKind::CORNER),
    ], false);
    let butt_curve = path(
        vec![curved_end, corners(&[[8.5, 38.5], [64.5, 38.5]], false)],
        vec![ink_entry([1., 0., 0., 1.], 20., Cap::Butt, Join::Round, vec![
            s(0, 0., [1., 0., 0., 1.], 0.), s(0, 1., [1., 0., 0., 1.], 0.),
            s(1, 0., [0., 0., 1., 1.], 1.), s(1, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_bc = render_with_pool(&tiles::derive(&butt_curve, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
    near(px_bc[32 * 80 + 34], [0., 0., 1., 1.], 1e-3, "curved Butt end does not cut a hole in blue arm");

    let arch = Subpath::new(&[
        Anchor::new([10.5, 50.5], [0., 0.], [10., -32.], layer_core::authored::vector::AnchorKind::CORNER),
        Anchor::new([70.5, 50.5], [-10., -32.], [0., 0.], layer_core::authored::vector::AnchorKind::CORNER),
    ], false);
    let smooth_cross = path(
        vec![arch, corners(&[[8.5, 18.5], [72.5, 18.5]], false)],
        vec![ink_entry([1., 0., 0., 1.], 20., Cap::Butt, Join::Round, vec![
            s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [1., 0., 0., 1.], 1.),
            s(1, 0., [0., 0., 1., 1.], 1.), s(1, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_arch = render_with_pool(&tiles::derive(&smooth_cross, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
    for step in 30..=70 {
        let t = step as f64 / 100.;
        let u = 1. - t;
        let cx = u.powi(3) * 10.5 + 3. * u * u * t * 20.5 + 3. * u * t * t * 60.5 + t.powi(3) * 70.5;
        let cy = u.powi(3) * 50.5 + 3. * u * u * t * 18.5 + 3. * u * t * t * 18.5 + t.powi(3) * 50.5;
        let (x, y) = (cx.round() as usize, (cy - 3.).round() as usize);
        near(px_arch[y * 80 + x], [1., 0., 0., 1.], 1e-3, "outer side of smooth curve keeps red without blue rays");
    }

    let square = path(
        vec![corners(&[[8.5, 32.5], [32.5, 32.5]], false), corners(&[[8.5, 38.5], [64.5, 38.5]], false)],
        vec![ink_entry([1., 0., 0., 1.], 20., Cap::Square, Join::Round, vec![
            s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [1., 0., 0., 1.], 1.),
            s(1, 0., [0., 0., 1., 1.], 1.), s(1, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_sq = render_with_pool(&tiles::derive(&square, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
    near(px_sq[32 * 80 + 34], [1., 0., 0., 1.], 1e-3, "inside Square extension keeps closer red arm");
    near(px_sq[23 * 80 + 41], [1., 0., 0., 1.], 1e-3, "Square cap corner stays covered by red");
    near(px_sq[32 * 80 + 44], [0., 0., 1., 1.], 1e-3, "past Square extension takes blue arm");

    let closed_butt = path(
        vec![corners(&[[20.5, 20.5], [60.5, 20.5], [60.5, 60.5], [20.5, 60.5]], true)],
        vec![ink_entry([1., 0., 0., 1.], 14., Cap::Butt, Join::Miter, vec![
            s(0, 0., [1., 0., 0., 1.], 1.), s(0, 1., [1., 0., 0., 1.], 1.),
            s(1, 0., [0., 1., 0., 1.], 1.), s(1, 1., [0., 1., 0., 1.], 1.),
            s(2, 0., [0., 0., 1., 1.], 1.), s(2, 1., [0., 0., 1., 1.], 1.),
            s(3, 0., [1., 1., 0., 1.], 1.), s(3, 1., [1., 1., 0., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_cl = render_with_pool(&tiles::derive(&closed_butt, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
    assert!(px_cl[16 * 80 + 16][3] > 0.99 && px_cl[16 * 80 + 16][0] > 0.9, "closed seam miter corner keeps ink");
    let closed_round_join = path(
        vec![corners(&[[20.5, 20.5], [60.5, 20.5], [60.5, 60.5], [20.5, 60.5]], true), corners(&[[8.5, 16.5], [40.5, 16.5]], false)],
        vec![ink_entry([1., 0., 0., 1.], 14., Cap::Butt, Join::Round, vec![
            s(0, 0., [1., 0., 0., 1.], 1.), s(3, 1., [1., 0., 0., 1.], 1.),
            s(4, 0., [0., 0., 1., 1.], 1.), s(4, 1., [0., 0., 1., 1.], 1.),
        ])],
        FillRule::NonZero,
    );
    let px_cr = render_with_pool(&tiles::derive(&closed_round_join, &f80), &[[1., 0., 0., 1.]], [80, 80], 1 << 20);
    near(px_cr[19 * 80 + 18], [1., 0., 0., 1.], 1e-3, "closed seam disk stays covered over crossing blue arm");

    let blue = RgbColor::new(RgbSpace::Srgb, [0., 0., 1., 1.]).unwrap();
    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        box_mode: GradientBox::Item,
        transform: Default::default(),
        stops: [(0., blue), (1., blue)].into(),
    });
    let mut grad_st = Stroke::new(Paint::Gradient { gradient: grad, unknown: None }, 8.);
    grad_st.cap = Cap::Round;
    grad_st.join = Join::Round;
    let ordered = path(
        vec![corners(&[[20.5, 20.5], [100.5, 20.5], [100.5, 60.5], [20.5, 60.5]], true)],
        vec![
            PaintEntry::Fill(Fill { paint: paint([0., 1., 0., 1.]), unknown: None }),
            ink_entry([1., 0., 0., 1.], 24., Cap::Round, Join::Round, vec![
                s(0, 0., [1., 0., 0., 1.], 1.), s(3, 1., [1., 0., 0., 1.], 1.),
            ]),
            PaintEntry::Stroke(grad_st),
        ],
        FillRule::NonZero,
    );
    let f128 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 8, 5] };
    let px_ord = render_with_pool(&tiles::derive(&ordered, &f128), &[[0., 1., 0., 1.], [1., 0., 0., 1.], [0.; 4]], [128, 80], 1 << 20);
    near(px_ord[40 * 128 + 60], [0., 1., 0., 1.], 1e-3, "fill stays underneath");
    near(px_ord[13 * 128 + 60], [1., 0., 0., 1.], 1e-3, "marked stroke sits above fill");
    near(px_ord[20 * 128 + 60], [0., 0., 1., 1.], 1e-3, "gradient stroke sits above marked stroke");
}

#[test]
fn direct_vector_ink_matches_outline_dedup_and_two_point_closed_line() {
    use layer_core::authored::vector::{InkProfile, InkStop, WidthKnot, WidthProfile};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::BlendSpace;

    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(true)])).unwrap();

    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let corners = |pts: &[[f64; 2]], closed| Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed);
    let render = |g: &LevelGeometry| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(1 << 20);
        let base = pool.allocate(&Arc::new(g.clone())).unwrap();
        let mut batch = Batch::default();
        batch.set_ink_palette((RgbSpace::Srgb, BlendSpace::Linear));
        batch.build(&[Layer { geometry: g, base, colors: &[[1., 0., 0., 1.]] }], [0, 0], [80, 80]);
        let (output, view) = crate::create_color_target(&r.device, [80, 80], "ink outline dedup test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };
    let near = |got: [f32; 4], want: [f32; 4], tol: f32, msg: &str| {
        for i in 0..4 { assert!((got[i] - want[i]).abs() <= tol, "{msg}[{i}]: got {got:?}, want {want:?}"); }
    };
    let f80 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 5, 5] };

    let mut st1 = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap()), 20.);
    st1.cap = Cap::Butt;
    st1.join = Join::Round;
    st1.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 0.), s(1, 1., [1., 0., 0., 1.], 0.),
        s(2, 0., [0., 0., 1., 1.], 1.), s(2, 1., [0., 0., 1., 1.], 1.),
    ]).unwrap()));
    let closed_two = path(
        vec![corners(&[[8.5, 32.5], [32.5, 32.5]], true), corners(&[[8.5, 38.5], [64.5, 38.5]], false)],
        vec![PaintEntry::Stroke(st1)],
        FillRule::NonZero,
    );
    let px1 = render(&tiles::derive(&closed_two, &f80));
    near(px1[32 * 80 + 34], [0., 0., 1., 1.], 1e-3, "closed two-point Butt line stays open so (34.5,32.5) is blue");

    let mut st2 = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap()), 20.);
    st2.cap = Cap::Butt;
    st2.join = Join::Round;
    st2.profile = Some(Arc::new(WidthProfile::new(vec![
        WidthKnot::new(0, 0., 0.2, 0.2),
        WidthKnot::new(0, 1., 1., 1.),
        WidthKnot::new(1, 0., 1., 1.),
        WidthKnot::new(2, 1., 1., 1.),
    ]).unwrap()));
    st2.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 1.), s(1, 1., [1., 0., 0., 1.], 1.),
        s(2, 0., [0., 0., 1., 1.], 1.), s(2, 1., [0., 0., 1., 1.], 1.),
    ]).unwrap()));
    let dup_start = path(
        vec![corners(&[[8.5, 32.5], [8.5, 32.5], [32.5, 32.5]], false), corners(&[[8.5, 44.5], [64.5, 44.5]], false)],
        vec![PaintEntry::Stroke(st2)],
        FillRule::NonZero,
    );
    let px2 = render(&tiles::derive(&dup_start, &f80));
    near(px2[37 * 80 + 11], [0., 0., 1., 1.], 1e-3, "duplicate start keeps first width factor so (11.5,37.5) is blue");
}

#[test]
fn mapped_vector_ink_groups_cuts_nonzero_pool_off_origin_and_mask_only() {
    use layer_core::authored::{Affine64, text::{Gradient, GradientBox, GradientKind, GradientMix, GradientSpread, GroupItem, StepEntry, StepList}};
    use layer_core::authored::vector::{InkProfile, InkStop};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::BlendSpace;

    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(false), kernel.pipeline_for(true)])).unwrap();

    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let corners = |pts: &[[f64; 2]], closed| Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed);
    let premul = |rgba: [f32; 4]| [rgba[0] * rgba[3], rgba[1] * rgba[3], rgba[2] * rgba[3], rgba[3]];
    let plan_cols = |plan: &DrawPlan, range: std::ops::Range<u32>| -> Vec<[f32; 4]> {
        plan.ops[range.start as usize..range.end as usize].iter().filter_map(|op| match op {
            PlanOp::Paint { paint, .. } => Some(paint.rgb().map_or([0.; 4], |c| premul(c.rgba))),
            _ => None,
        }).collect()
    };
    let run_gpu = |geo: &LevelGeometry, cols: &[[f32; 4]], origin: [i64; 2], size: [u32; 2], pad_words: u32| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(64 << 20);
        if pad_words > 0 {
            let dummy = Arc::new(LevelGeometry { words: vec![0xdead_beef; pad_words as usize], ..Default::default() });
            pool.allocate(&dummy).unwrap();
        }
        let base = pool.allocate(&Arc::new(geo.clone())).unwrap();
        assert!(base >= pad_words);
        let mut batch = Batch::default();
        batch.set_palette((RgbSpace::Srgb, BlendSpace::Linear));
        batch.build(&[Layer { geometry: geo, base, colors: cols }], origin, size);
        let (output, view) = crate::create_color_target(&r.device, size, "mapped ink test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };
    let near = |got: [f32; 4], want: [f32; 4], tol: f32, msg: &str| {
        for i in 0..4 { assert!((got[i] - want[i]).abs() <= tol, "{msg}[{i}]: got {got:?}, want {want:?}"); }
    };

    let mut ink_st = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap()), 20.);
    ink_st.cap = Cap::Round;
    ink_st.join = Join::Round;
    ink_st.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(0, 1., [0., 0., 1., 1.], 1.),
    ]).unwrap()));
    let line_item = PathItem::new(
        ItemId(1),
        Arc::new(PathGeometry::new(vec![corners(&[[20.5, 56.5], [108.5, 56.5]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(ink_st.clone())])),
    );
    let f128 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 8, 8] };

    let alone_obj = VectorObject::from_records(vec![Record::Path(line_item.clone())]);
    let alone_plan = alone_obj.draw_plan();
    let alone_range = alone_plan.item(ItemId(1)).unwrap().op_range.clone();
    let alone_geo = tiles::derive_plan_range(&alone_plan, alone_range.clone(), &f128);
    let alone_px = run_gpu(&alone_geo, &plan_cols(&alone_plan, alone_range), [0, 0], [128, 128], 0);

    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Linear,
        transform: Default::default(),
        stops: [(0., RgbColor::new(RgbSpace::Srgb, [0., 1., 0., 1.]).unwrap()), (1., RgbColor::new(RgbSpace::Srgb, [1., 1., 0., 1.]).unwrap())].into(),
    });
    let grad_item = PathItem::new(
        ItemId(2),
        Arc::new(PathGeometry::new(vec![corners(&[[16., 8.], [112., 8.], [112., 24.], [16., 24.]], true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: grad, unknown: None }, unknown: None })])),
    );
    let grp_obj = VectorObject::from_records(vec![
        Record::Group(GroupItem::new(ItemId(10))),
        Record::Path(line_item),
        Record::Path(grad_item),
        Record::End,
    ]);
    let grp_plan = grp_obj.draw_plan();
    let grp_range = grp_plan.item(ItemId(10)).unwrap().op_range.clone();
    let grp_geo = tiles::derive_plan_range(&grp_plan, grp_range.clone(), &f128);
    let grp_px = run_gpu(&grp_geo, &plan_cols(&grp_plan, grp_range), [0, 0], [128, 128], 0);
    let diff = crate::test_support::max_error(&alone_px[36 * 128..80 * 128], &grp_px[36 * 128..80 * 128]);
    assert!(diff < 1e-4, "marked path alone vs inside gradient group differs by {diff}");

    let mut solid_st = ink_st.clone();
    solid_st.width = 96.;
    let solid_item = PathItem::new(
        ItemId(3),
        Arc::new(PathGeometry::new(vec![corners(&[[16., 16.], [112., 16.], [112., 112.], [16., 112.]], true)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: paint([0., 1., 0., 1.]), unknown: None })])),
    );
    let solid_line = PathItem::new(
        ItemId(4),
        Arc::new(PathGeometry::new(vec![corners(&[[20.5, 64.5], [108.5, 64.5]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(solid_st)])),
    );
    let solid_obj = VectorObject::from_records(vec![
        Record::Group(GroupItem::new(ItemId(11))),
        Record::Path(solid_line),
        Record::Path(solid_item),
        Record::End,
    ]);
    let solid_plan = solid_obj.draw_plan();
    let solid_range = solid_plan.item(ItemId(11)).unwrap().op_range.clone();
    let solid_geo = tiles::derive_plan_range(&solid_plan, solid_range.clone(), &f128);
    assert!(solid_geo.tiles.iter().any(|t| (t.kind & 15) == tiles::SOLID && t.count == 0 && tiles::is_ink_paint(t.kind)));
    let solid_px = run_gpu(&solid_geo, &plan_cols(&solid_plan, solid_range), [0, 0], [128, 128], 1024);
    near(solid_px[64 * 128 + 20], [1., 0., 0., 1.], 1e-3, "zero-count SOLID interior start with nonzero pool base");
    near(solid_px[64 * 128 + 64], [0.5, 0., 0.5, 1.], 1e-2, "zero-count SOLID interior midpoint with nonzero pool base");
    near(solid_px[64 * 128 + 108], [0., 0., 1., 1.], 1e-3, "zero-count SOLID interior end with nonzero pool base");

    for (label, transform, clip_x, probe_x) in [
        ("identity off-origin cut", Affine64::default(), 220.5, 220usize),
        ("2x stretched off-origin cut", Affine64([2., 0., 0., 1., -160., 0.]), 220.25, 280usize),
    ] {
        let mut clipped = PathItem::new(
            ItemId(5),
            Arc::new(PathGeometry::new(vec![corners(&[[180.5, 120.5], [260.5, 120.5]], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(ink_st.clone())])),
        );
        clipped.clip = Some(Arc::new((
            PathGeometry::new(vec![corners(&[[160., 96.], [clip_x, 96.], [clip_x, 160.], [160., 160.]], true)]).unwrap(),
            FillRule::NonZero,
        )));
        let cut_obj = VectorObject::from_records(vec![Record::Path(clipped)]);
        let cut_plan = cut_obj.draw_plan();
        let cut_range = cut_plan.item(ItemId(5)).unwrap().op_range.clone();
        let f_off = Frame { scale: 1., origin: [0.; 2], transform, clip: [10, 6, 26, 10] };
        let cut_geo = tiles::derive_plan_range(&cut_plan, cut_range.clone(), &f_off);
        let cut_px = run_gpu(&cut_geo, &plan_cols(&cut_plan, cut_range), [160, 96], [256, 64], 512);
        let px = |wx: usize, wy: usize| cut_px[(wy - 96) * 256 + (wx - 160)];
        assert!(px(probe_x - 16, 120)[3] > 0.99 && px(probe_x - 16, 120)[0] > 0.5, "{label} inside cut: {:?}", px(probe_x - 16, 120));
        near(px(probe_x + 16, 120), [0.; 4], 1e-3, label);
        near(px(probe_x, 120), [0.25, 0., 0.25, 0.5], 0.04, label);
    }

    let mask_child = PathItem::new(
        ItemId(6),
        Arc::new(PathGeometry::new(vec![corners(&[[20.5, 56.5], [108.5, 56.5]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(ink_st)])),
    );
    let mut mask_group = GroupItem::new(ItemId(12));
    mask_group.steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Fill(Fill { paint: paint([0., 1., 0., 1.]), unknown: None })),
    ])));
    let mask_obj = VectorObject::from_records(vec![Record::Group(mask_group), Record::Path(mask_child), Record::End]);
    let mask_plan = mask_obj.draw_plan();
    let mask_range = mask_plan.item(ItemId(12)).unwrap().op_range.clone();
    let mask_geo = tiles::derive_plan_range(&mask_plan, mask_range.clone(), &f128);
    assert!(!mask_geo.has_rich && mask_geo.tiles.iter().all(|t| !tiles::is_ink_paint(t.kind)), "mask-only PathStroke must stay plain");
    let mask_px = run_gpu(&mask_geo, &plan_cols(&mask_plan, mask_range), [0, 0], [128, 128], 0);
    near(mask_px[56 * 128 + 64], [0., 1., 0., 1.], 1e-3, "mask-only PathStroke draws plain green fill");
}

#[test]
fn perspective_vector_ink_places_color_stops_exactly() {
    use layer_core::authored::{Affine64, text::{GroupItem, StepEntry, StepList, StepOp}};
    use layer_core::authored::vector::{InkProfile, InkStop};
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::BlendSpace;

    let r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let kernel = Kernel::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([kernel.pipeline_for(false), kernel.pipeline_for(true)])).unwrap();

    let s = |segment, t, rgba, flow| InkStop { segment, t, rgba, flow };
    let corners = |pts: &[[f64; 2]], closed| Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed);
    let premul = |rgba: [f32; 4]| [rgba[0] * rgba[3], rgba[1] * rgba[3], rgba[2] * rgba[3], rgba[3]];
    let plan_cols = |plan: &DrawPlan, range: std::ops::Range<u32>| -> Vec<[f32; 4]> {
        plan.ops[range.start as usize..range.end as usize].iter().filter_map(|op| match op {
            PlanOp::Paint { paint, .. } => Some(paint.rgb().map_or([0.; 4], |c| premul(c.rgba))),
            _ => None,
        }).collect()
    };
    let run_gpu = |geo: &LevelGeometry, cols: &[[f32; 4]], origin: [i64; 2], size: [u32; 2]| -> Vec<[f32; 4]> {
        let mut pool = Pool::new(64 << 20);
        let base = pool.allocate(&Arc::new(geo.clone())).unwrap();
        let mut batch = Batch::default();
        batch.set_palette((RgbSpace::Srgb, BlendSpace::Linear));
        batch.build(&[Layer { geometry: geo, base, colors: cols }], origin, size);
        let (output, view) = crate::create_color_target(&r.device, size, "perspective ink test");
        let mut uploads = crate::Uploads::new(&r.device, 1 << 20);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut arena = Arena::default();
        let buffer = pool.flush(&r.device, &mut encoder, &mut uploads).unwrap();
        kernel.encode(&r.device, &mut encoder, &mut uploads, &mut arena, &batch, &buffer, &view).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::float_pixels(&r, &output)
    };
    let near = |got: [f32; 4], want: [f32; 4], tol: f32, msg: &str| {
        for i in 0..4 { assert!((got[i] - want[i]).abs() <= tol, "{msg}[{i}]: got {got:?}, want {want:?}"); }
    };

    let red = RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
    let mut ink_st = Stroke::new(Paint::color(red), 16.);
    ink_st.cap = Cap::Butt;
    ink_st.join = Join::Round;
    ink_st.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(0, 0.75, [1., 0., 0., 1.], 1.),
        s(0, 0.77, [1., 0., 0., 1.], 0.),
        s(0, 1., [1., 0., 0., 1.], 0.),
    ]).unwrap()));
    let line_geo = Arc::new(PathGeometry::new(vec![corners(&[[32., 72.], [224., 72.]], false)]).unwrap());
    let ink_item = PathItem::new(ItemId(1), line_geo.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(ink_st.clone())])));

    let persp = StepOp::Perspective {
        rect: [32., 64., 192., 16.],
        corners: [[80., 64.], [176., 64.], [224., 80.], [32., 80.]],
    };
    let mut grp = GroupItem::new(ItemId(10));
    grp.steps = Some(Arc::new(StepList::new(vec![StepEntry::Map { op: Arc::new(persp.clone()), unknown: None }, StepEntry::Contents { unknown: None }])));
    let obj = VectorObject::from_records(vec![Record::Group(grp), Record::Path(ink_item.clone()), Record::End]);
    let plan = obj.draw_plan();
    let range = plan.item(ItemId(10)).unwrap().op_range.clone();
    let f = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 0, 16, 8] };
    let geo = tiles::derive_plan_range(&plan, range.clone(), &f);
    let px = run_gpu(&geo, &plan_cols(&plan, range), [0, 0], [256, 128]);
    near(px[71 * 256 + 175], [1., 0., 0., 1.], 1e-3, "perspective ink keeps red at (175.5, 71.5)");
    near(px[75 * 256 + 190], [0.; 4], 1e-3, "perspective ink fades to zero past t=0.77 at (190.5, 75.5)");

    let mut plain_st = ink_st.clone();
    plain_st.ink_profile = None;
    let plain_item = PathItem::new(ItemId(2), line_geo, Arc::new(Style::new(vec![PaintEntry::Stroke(plain_st)])));
    let mut plain_grp = GroupItem::new(ItemId(11));
    plain_grp.steps = Some(Arc::new(StepList::new(vec![StepEntry::Map { op: Arc::new(persp), unknown: None }, StepEntry::Contents { unknown: None }])));
    let plain_obj = VectorObject::from_records(vec![Record::Group(plain_grp), Record::Path(plain_item), Record::End]);
    let plain_plan = plain_obj.draw_plan();
    let plain_range = plain_plan.item(ItemId(11)).unwrap().op_range.clone();
    let plain_geo = tiles::derive_plan_range(&plain_plan, plain_range.clone(), &f);
    assert!(!plain_geo.has_rich && plain_geo.tiles.iter().all(|t| !tiles::is_ink_paint(t.kind)), "plain line in perspective stays plain");
    let plain_px = run_gpu(&plain_geo, &plan_cols(&plain_plan, plain_range), [0, 0], [256, 128]);
    near(plain_px[71 * 256 + 175], [1., 0., 0., 1.], 1e-3, "plain line in perspective red at (175.5, 71.5)");
    near(plain_px[75 * 256 + 190], [1., 0., 0., 1.], 1e-3, "plain line in perspective stays red at (190.5, 75.5)");

    let aff = Affine64([0.75, 0.1, -0.05, 0.9, 20., 12.]);
    let mut aff_grp = GroupItem::new(ItemId(12));
    aff_grp.steps = Some(Arc::new(StepList::new(vec![StepEntry::Map { op: Arc::new(StepOp::Affine(aff)), unknown: None }, StepEntry::Contents { unknown: None }])));
    let aff_obj = VectorObject::from_records(vec![Record::Group(aff_grp), Record::Path(ink_item.clone()), Record::End]);
    let aff_plan = aff_obj.draw_plan();
    let aff_range = aff_plan.item(ItemId(12)).unwrap().op_range.clone();
    let aff_geo = tiles::derive_plan_range(&aff_plan, aff_range.clone(), &f);
    let aff_px = run_gpu(&aff_geo, &plan_cols(&aff_plan, aff_range), [0, 0], [256, 128]);
    let direct_geo = tiles::derive(&ink_item, &Frame { transform: aff, ..f });
    let direct_px = run_gpu(&direct_geo, &[[1., 0., 0., 1.]], [0, 0], [256, 128]);
    let diff = crate::test_support::max_error(&aff_px, &direct_px);
    assert!(diff < 1e-5, "affine group ink matches direct affine frame: max diff {diff}");

    let mut zero_i_st = Stroke::new(Paint::color(red), 20.);
    zero_i_st.cap = Cap::Butt;
    zero_i_st.join = Join::Round;
    zero_i_st.ink_profile = Some(Arc::new(InkProfile::new(vec![
        s(0, 0., [1., 0., 0., 1.], 1.),
        s(0, 0.49, [1., 0., 0., 1.], 1.),
        s(0, 0.51, [0., 0., 1., 1.], 1.),
        s(0, 1., [0., 0., 1., 1.], 1.),
    ]).unwrap()));
    let zero_i_item = PathItem::new(
        ItemId(3),
        Arc::new(PathGeometry::new(vec![corners(&[[0., 50.], [100., 50.]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(zero_i_st)])),
    );
    let zero_i_persp = StepOp::Perspective {
        rect: [0., 0., 100., 100.],
        corners: [[10., 400.], [90., 400.], [100., 500.], [0., 500.]],
    };
    let mut zero_i_grp = GroupItem::new(ItemId(13));
    zero_i_grp.steps = Some(Arc::new(StepList::new(vec![StepEntry::Map { op: Arc::new(zero_i_persp), unknown: None }, StepEntry::Contents { unknown: None }])));
    let zero_i_obj = VectorObject::from_records(vec![Record::Group(zero_i_grp), Record::Path(zero_i_item), Record::End]);
    let zero_i_plan = zero_i_obj.draw_plan();
    let zero_i_range = zero_i_plan.item(ItemId(13)).unwrap().op_range.clone();
    let f400 = Frame { scale: 1., origin: [0.; 2], transform: Default::default(), clip: [0, 24, 8, 32] };
    let zero_i_geo = tiles::derive_plan_range(&zero_i_plan, zero_i_range.clone(), &f400);
    let zero_i_px = run_gpu(&zero_i_geo, &plan_cols(&zero_i_plan, zero_i_range), [0, 384], [128, 128]);
    near(zero_i_px[(444 - 384) * 128 + 30], [1., 0., 0., 1.], 1e-3, "vanishing-line-at-origin perspective stays red on left");
    near(zero_i_px[(444 - 384) * 128 + 70], [0., 0., 1., 1.], 1e-3, "vanishing-line-at-origin perspective stays blue on right");
}

#[test]
#[ignore = "writes SPIR-V of the vector coverage kernel for the Mali Offline Compiler"]
fn coverage_kernel_spirv() {
    let out = std::env::var("CAPY_KERNEL_SPIRV").expect("CAPY_KERNEL_SPIRV names the output file");
    let module = naga::front::wgsl::parse_str(include_str!("coverage.wgsl")).unwrap();
    let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all()).validate(&module).unwrap();
    let pipeline = naga::back::spv::PipelineOptions { shader_stage: naga::ShaderStage::Compute, entry_point: "main".into() };
    let options = naga::back::spv::Options { lang_version: (1, 3), ..Default::default() };
    let words = naga::back::spv::write_vec(&module, &info, &options, Some(&pipeline)).unwrap();
    std::fs::write(out, words.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
}
