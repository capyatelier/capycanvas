use super::*;

type Preset = (u8, bool, [f64; 2], [f64; 3], [usize; 2], Point);
const PRESETS: [Preset; 18] = [
    (1, false, [256., 96.], [0.3, 0.35, -0.2], [1, 1], [65.02882108526619, -13.582932108078165]),
    (2, true, [96., 256.], [0.3, 0.35, -0.2], [3, 1], [156.35795096179402, 62.543239475209624]),
    (3, false, [96., 256.], [-0.5, 0.35, -0.2], [1, 0], [22.96925816415557, 44.88925816415558]),
    (4, true, [256., 96.], [0.3, 0.35, -0.2], [2, 2], [150.78409944448313, 67.78746790898936]),
    (5, false, [256., 96.], [0.3, 0.35, -0.2], [1, 0], [72.00820703909227, -38.787895012145896]),
    (6, true, [96., 256.], [-0.5, 0.35, -0.2], [2, 0], [78.4470996024366, -45.07290039756341]),
    (7, false, [96., 256.], [0.3, 0.35, -0.2], [3, 1], [201.4327641019919, 90.6291891106389]),
    (8, true, [256., 96.], [0.3, 0.35, -0.2], [0, 2], [111.95733333333334, 58.77333333333333]),
    (9, false, [256., 96.], [-0.5, 0.35, -0.2], [2, 2], [167.49037037037039, 137.33333333333331]),
    (10, true, [96., 256.], [0.3, 0.35, -0.2], [3, 1], [180.8, 69.40444444444444]),
    (11, false, [96., 256.], [0.3, 0.35, -0.2], [1, 0], [29.173333333333332, 182.10133333333332]),
    (12, true, [256., 96.], [-0.5, 0.35, -0.2], [1, 2], [167.82222222222222, 32.39111111111111]),
    (13, false, [256., 96.], [0.3, 0.35, -0.2], [1, 0], [77.79555555555555, -4.799999999999988]),
    (14, true, [96., 256.], [0.3, 0.35, -0.2], [2, 0], [67.19999999999999, 12.799999999999994]),
    (15, false, [96., 256.], [-0.5, 0.35, -0.2], [2, 1], [11.591111111111097, 80.35555555555555]),
    (1, false, [256., 96.], [1., 0., 0.], [0, 0], [-96., 96.]),
    (1, true, [96., 256.], [0., 0.35, -0.2], [1, 2], [33.06666666666666, 166.02074074074073]),
    (15, true, [96., 256.], [-1., 0., 0.], [1, 1], [128., 85.33333333333333]),
];
const BOX: [f64; 4] = [10., 20., 300., 90.];
const INK: [f64; 4] = [10., 20., 310., 110.];

fn bend(style: u8, vertical: bool, bend: f64) -> StepOp { StepOp::Bend { style, vertical, bend, hd: 0., vd: 0., rect: BOX } }
fn map(op: &StepOp) -> PlaneMap { PlaneMap::new(op).unwrap() }
fn near(a: Point, b: Point, reach: f64) -> bool { length(sub(a, b)) <= reach }
fn straight(from: Point, to: Point) -> Segment { Segment { from, control: [from, to], to } }
fn closed(points: &[Point]) -> Vec<Segment> { (0..points.len()).map(|i| straight(points[i], points[(i + 1) % points.len()])).collect() }
fn distance(p: Point, ring: &[Point]) -> f64 {
    (0..ring.len()).map(|i| {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        let along = sub(b, a);
        let t = ((p[0] - a[0]) * along[0] + (p[1] - a[1]) * along[1]) / (along[0] * along[0] + along[1] * along[1]).max(1e-30);
        length(sub(p, lerp(a, b, t.clamp(0., 1.))))
    }).fold(f64::INFINITY, f64::min)
}
fn tent(slope: f64) -> StepOp {
    let columns = [0., 1. / 3., 2. / 3., 1., 2. / 3., 1. / 3., 0.];
    let controls = (0..4).flat_map(|j| columns.iter().enumerate().map(move |(i, x)| [*x, f64::from(j) / 3. + slope * i as f64 / 6.])).collect();
    StepOp::Grid { rect: [0., 0., 1., 1.], u: [0., 0.5, 1.].into(), v: [0., 1.].into(), controls }
}

#[test]
fn the_fifteen_bends_have_the_controls_measured_in_photocraft() {
    for (style, vertical, [w, h], [b, hd, vd], [column, row], expected) in PRESETS {
        let PlaneMap::Patches(patches) = map(&StepOp::Bend { style, vertical, bend: b, hd, vd, rect: [0., 0., w, h] }) else { panic!() };
        assert!(near(patches.controls[row * 4 + column], expected, 1e-9), "{style} {vertical}: {:?} {expected:?}", patches.controls[row * 4 + column]);
    }
    assert!(PlaneMap::new(&bend(16, false, 0.2)).is_none());
    assert!(PlaneMap::new(&bend(0, false, 0.2)).is_none());
}

#[test]
fn a_bend_of_zero_leaves_every_point_also_far_outside() {
    for style in 0..=15 { for vertical in [false, true] { for p in [[10., 20.], [111., 73.], [-400., 900.]] {
        assert!(near(map(&bend(style, vertical, 0.)).map(p).unwrap(), p, 1e-6), "{style}");
    } } }
}

#[test]
fn a_ring_follows_the_bend_within_the_tolerance_and_keeps_its_edge_ids() {
    let ring = Ring::new(vec![[-20., 30.], [330., 30.], [330., 100.], [-20., 100.]], vec![4, 5, 6, 7]);
    for style in 1..=15 { for vertical in [false, true] {
        let map = map(&bend(style, vertical, 0.7));
        let bent = map.map_ring(&ring, 0.1);
        assert_eq!(bent.points.len(), bent.edge_ids.len());
        assert!(bent.edge_ids.windows(2).all(|w| w[0] <= w[1]) && bent.edge_ids.first() == Some(&4) && bent.edge_ids.last() == Some(&7));
        for at in 0..4 { for k in 0..50 {
            let source = lerp(ring.points[at], ring.points[(at + 1) % 4], f64::from(k) / 50.);
            assert!(distance(map.map(source).unwrap(), &bent.points) <= 0.1, "{style} {vertical}");
        } }
        let from = |t: f64| lerp([12., 31.], [240., 88.], t);
        let steps = (0..100).map(|k| length(sub(map.map(from(f64::from(k + 1) / 100.)).unwrap(), map.map(from(f64::from(k) / 100.)).unwrap())) / length(sub(from(0.01), from(0.))));
        assert!(steps.fold(0., f64::max) <= map.stretch([12., 31., 240., 88.]) * 1.0001);
    } }
}

#[test]
fn curves_follow_a_bend_and_stay_few() {
    let circle = [[1., 0.], [0., 1.], [-1., 0.], [0., -1.]].map(|[x, y]: Point| [160. + 80. * x, 65. + 40. * y]);
    let round: Vec<Segment> = (0..4).map(|i| {
        let (a, b) = (circle[i], circle[(i + 1) % 4]);
        let pull = |p: Point, q: Point| if i % 2 == 0 { [p[0], p[1] + (q[1] - p[1]) * 0.5523] } else { [p[0] + (q[0] - p[0]) * 0.5523, p[1]] };
        let back = |p: Point, q: Point| if i % 2 == 0 { [p[0] + (q[0] - p[0]) * 0.5523, p[1]] } else { [p[0], p[1] + (q[1] - p[1]) * 0.5523] };
        Segment { from: a, control: [pull(a, b), back(b, a)], to: b }
    }).collect();
    for (style, most) in [(1, 12), (9, 24), (15, 40)] {
        let map = map(&bend(style, false, 0.6));
        let bent = map.map_curves(&round, 0.05);
        assert!(bent.len() <= most, "{style}: {}", bent.len());
        let outline: Vec<Point> = bent.iter().flat_map(|s| (0..32).map(|k| s.point(f64::from(k) / 32.))).collect();
        for segment in &round { for k in 0..32 { assert!(distance(map.map(segment.point(f64::from(k) / 32.)).unwrap(), &outline) < 0.06); } }
    }
    let turned = PlaneMap::Affine(Affine64([0., 2., -2., 0., 5., 6.]));
    assert_eq!(turned.map_curves(&closed(&[[0., 0.], [10., 0.], [10., 5.]]), 0.1).len(), 3);
    assert!(turned.map_curves(&closed(&[[0., 0.], [10., 0.], [10., 5.]]), 0.1).iter().all(Segment::is_line));
}

#[test]
fn perspective_maps_its_corners_and_stops_at_the_horizon() {
    let corners = [[0., 0.], [100., 20.], [100., 80.], [0., 100.]];
    let plane = Homography::new([0., 0., 50., 100.], corners).unwrap();
    for (source, corner) in [[0., 0.], [50., 0.], [50., 100.], [0., 100.]].into_iter().zip(corners) {
        assert!(near(PlaneMap::Perspective(plane).map(source).unwrap(), corner, 1e-9));
    }
    assert!((plane.weight([0., 0.]) - 1.).abs() < 1e-12);
    for wrong in [[[0., 0.], [0., 100.], [100., 80.], [100., 20.]], [[0., 0.], [100., 100.], [100., 0.], [0., 100.]], [[0., 0.], [50., 0.], [100., 0.], [0., 100.]]] {
        assert!(Homography::new([0., 0., 50., 100.], wrong).is_none());
    }

    let (map, inside) = (PlaneMap::Perspective(plane), [5., 5., 45., 90.]);
    for from in [[5., 5.], [44., 6.], [20., 60.], [44., 89.]] { for step in [[1e-3, 0.], [0., 1e-3], [7e-4, 7e-4]] {
        assert!(length(sub(map.map(add(from, step)).unwrap(), map.map(from).unwrap())) <= map.stretch(inside) * length(step));
    } }

    let tilted = Homography { matrix: [1., 0., 0., 0., 1., 0., -0.01, 0., 1.], least: 0.5 / 64. };
    assert_eq!(tilted, Homography::new([0., 0., 50., 100.], [[0., 0.], [100., 0.], [100., 200.], [0., 100.]]).unwrap());
    let map = PlaneMap::Perspective(tilted);
    assert!(map.map([99.21, 0.]).is_some() && map.map([99.22, 0.]).is_none());
    let whole = vec![[0., 0.], [200., 0.], [200., 10.], [0., 10.]];
    let cut = map.map_ring(&Ring::new(whole.clone(), vec![1, 2, 3, 4]), 0.1);
    assert_eq!(cut.edge_ids, [1, CLIP_EDGE, 3, 4]);
    let edge = 99.21875;
    assert!(near(cut.points[1], [edge / (0.5 / 64.), 0.], 1e-6) && near(cut.points[2], [edge / (0.5 / 64.), 10. / (0.5 / 64.)], 1e-6));
    let curves = map.map_curves(&closed(&whole), 0.1);
    assert_eq!(curves.len(), 4);
    assert!(curves.iter().all(|s| s.is_line()) && near(curves[0].to, cut.points[1], 1e-3) && near(curves[2].from, cut.points[2], 1e-3));
    assert!(map.map_ring(&Ring::simple(vec![[150., 0.], [200., 0.], [200., 10.]]), 0.1).points.is_empty());
    assert!(map.map_curves(&closed(&[[150., 0.], [200., 0.], [200., 10.]]), 0.1).is_empty());
}

#[test]
fn a_mesh_lies_on_the_surface_and_finds_its_way_back() {
    for op in [bend(1, false, 0.8), bend(9, true, -0.5), bend(12, false, 0.4)] {
        let map = map(&op);
        let PlaneMap::Patches(patches) = &map else { panic!() };
        let bounds = [-10., 10., 330., 120.];
        let mesh = patches.mesh(bounds, 0.25);
        assert_eq!(mesh.positions.len(), mesh.columns.len() * mesh.rows.len());
        assert_eq!([mesh.columns[0], mesh.rows[0], *mesh.columns.last().unwrap(), *mesh.rows.last().unwrap()], bounds);
        let stride = mesh.columns.len();
        for row in 0..mesh.rows.len() - 1 { for column in 0..stride - 1 {
            let middle = lerp(mesh.positions[row * stride + column], mesh.positions[(row + 1) * stride + column + 1], 0.5);
            let source = [(mesh.columns[column] + mesh.columns[column + 1]) / 2., (mesh.rows[row] + mesh.rows[row + 1]) / 2.];
            assert!(near(map.map(source).unwrap(), middle, 0.25));
        } }
        for source in [[40., 40.], [200., 95.], [-5., 15.]] {
            assert!(near(map.unmap(map.map(source).unwrap(), bounds).unwrap(), source, 1e-6));
        }
        assert!(map.unmap([4000., 4000.], bounds).is_none());
    }
    let wall = map(&StepOp::Perspective { rect: BOX, corners: [[0., 0.], [100., 20.], [100., 80.], [0., 100.]] });
    assert!(near(wall.unmap(wall.map([70., 60.]).unwrap(), INK).unwrap(), [70., 60.], 1e-9));
}

#[test]
fn a_grid_folded_in_two_shows_the_lower_then_the_right_source() {
    let found = |slope: f64| {
        let PlaneMap::Patches(patches) = map(&tent(slope)) else { panic!() };
        assert!(!patches.one_to_one([0., 0., 1., 1.]));
        patches.mesh([0., 0., 1., 1.], 0.01).source_at([0.5, 0.58]).unwrap()
    };
    assert!(near(found(0.125), [0.25, 0.54875], 1e-9), "{:?}", found(0.125));
    assert!(near(found(0.), [0.75, 0.58], 1e-9), "{:?}", found(0.));
    let folded = map(&tent(0.));
    let last = folded.unmap([0.5, 0.3], [0., 0., 1., 1.]).unwrap();
    assert!(near(folded.unmap(last, [0., 0., 1., 1.]).unwrap(), [0.625, 0.3], 1e-9));
}

#[test]
fn a_line_across_grid_patches_turns_at_the_break() {
    let ring = map(&tent(0.)).map_ring(&Ring::simple(vec![[0., 0.2], [1., 0.2], [1., 0.4], [0., 0.4]]), 0.01);
    assert!(ring.points.iter().any(|p| near(*p, [1., 0.2], 1e-9)) && ring.points.iter().any(|p| near(*p, [1., 0.4], 1e-9)));
    let curves = map(&tent(0.)).map_curves(&closed(&[[0., 0.2], [1., 0.2], [1., 0.4], [0., 0.4]]), 0.001);
    assert!(curves.iter().any(|s| near(s.to, [1., 0.2], 1e-6)));
}

#[test]
fn a_bend_stops_before_letters_fold() {
    let limits = |style: u8, vertical: bool| bend_limits(&bend(style, vertical, 0.), INK);
    assert_eq!(limits(1, false), [-1., 1.]);
    let [least, most] = limits(5, false);
    assert!(least > -0.5 && least < -0.3 && most == 1., "{least} {most}");
    for style in 1..=15 { for vertical in [false, true] {
        let limits = limits(style, vertical);
        assert!(limits[0] <= -0.1 && limits[1] >= 0.1, "{style} {vertical} {limits:?}");
        for (limit, beyond) in limits.into_iter().zip([-0.01, 0.01]) {
            assert!(map(&bend(style, vertical, limit)).one_to_one(INK));
            assert!(limit.abs() == 1. || !map(&bend(style, vertical, limit + beyond)).one_to_one(INK));
        }
    } }
}
