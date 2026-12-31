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
