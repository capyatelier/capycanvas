use super::*;

fn at(x: f32, y: f32) -> Point { Point { x, y } }

fn sampled(strip: &EdgeStrip, picture: impl Fn(f32, f32) -> f32) -> Vec<Color> {
    let side = strip.side as i32;
    strip.rows.iter().flat_map(|&[x, y, nx, ny]| (-side..=side).map(move |column| {
        let away = column as f32 * strip.spacing;
        [x + nx * away, y + ny * away]
    })).map(|[x, y]| {
        let inside = picture(x, y);
        [30. + 45. * inside, -10. + 35. * inside, 20. - 50. * inside, 100.]
    }).collect()
}

fn soft(distance: f32) -> f32 { (distance + 0.5).clamp(0., 1.) }
fn disc(x: f32, y: f32) -> f32 { soft(100. - (x - 200.).hypot(y - 200.)) }
fn square(x: f32, y: f32) -> f32 { soft((x - 60.).min(y - 80.)) }
fn from_disc(point: Point) -> f32 { ((point.x - 200.).hypot(point.y - 200.) - 100.).abs() }

fn settle_with(trace: &mut EdgeTrace, picture: impl Fn(f32, f32) -> f32, map: Option<&EdgeMap>) -> usize {
    let mut solves = 0;
    while let Some(strip) = trace.strip() {
        trace.solve(&strip, &sampled(&strip, &picture), map);
        solves += 1;
    }
    solves
}

fn settle(trace: &mut EdgeTrace, picture: impl Fn(f32, f32) -> f32) -> usize {
    settle_with(trace, picture, None)
}

fn arc(from: f32, to: f32, steps: usize, radius: impl Fn(f32) -> f32) -> Vec<Point> {
    (0..=steps).map(|step| {
        let angle = from + (to - from) * step as f32 / steps as f32;
        at(200. + radius(angle) * angle.cos(), 200. + radius(angle) * angle.sin())
    }).collect()
}

const EXTENT: [u32; 2] = [500, 500];

#[test]
fn stored_strips_give_the_reference_paths() {
    let mut bytes = include_bytes!("fixtures/edge_strips.bin").as_slice();
    let mut cases = 0;
    let mut no_map_cases = 0;
    while !bytes.is_empty() {
        let [rows, reach, fixed, width, height, kind] = std::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]) as usize);
        let spacing = f32::from_le_bytes(bytes[12..16].try_into().unwrap());
        let row_bytes = rows * 16;
        let strip_rows: std::sync::Arc<[[f32; 4]]> = bytes[16..16 + row_bytes]
            .as_chunks::<16>().0.iter()
            .map(|chunk| std::array::from_fn(|i| f32::from_le_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap())))
            .collect();
        let strip = EdgeStrip { rows: strip_rows, spacing, side: (reach + MARGIN) as u32 };
        let cells = rows * (2 * (reach + MARGIN) + 1);
        let color_start = 16 + row_bytes;
        let colors: Vec<Color> = bytes[color_start..color_start + cells * 3].as_chunks::<3>().0.iter()
            .map(|&[l, a, b]| [f32::from(l), f32::from(a) - 128., f32::from(b) - 128., 100.]).collect();
        bytes = &bytes[color_start + cells * 3..];
        let map = if kind > 0 {
            let map_w = u16::from_le_bytes([bytes[0], bytes[1]]) as u32;
            let map_h = u16::from_le_bytes([bytes[2], bytes[3]]) as u32;
            let origin = [
                f32::from_le_bytes(bytes[4..8].try_into().unwrap()),
                f32::from_le_bytes(bytes[8..12].try_into().unwrap()),
            ];
            let scale = [
                f32::from_le_bytes(bytes[12..16].try_into().unwrap()),
                f32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            ];
            let count = (map_w as usize) * (map_h as usize);
            let map = EdgeMap::new(&bytes[20..20 + count], map_w, map_h, origin, scale).unwrap();
            bytes = &bytes[20 + count..];
            Some(map)
        } else {
            no_map_cases += 1;
            None
        };
        let extent = [width as u32, height as u32];
        if kind == 2 {
            let expected = at(
                f32::from_le_bytes(bytes[0..4].try_into().unwrap()),
                f32::from_le_bytes(bytes[4..8].try_into().unwrap()),
            );
            assert_eq!(snapped_corner(&strip, &colors, extent, 2. * reach as f32 * strip.spacing, map.as_ref()), expected, "case {cases}");
            bytes = &bytes[8..];
        } else {
            let ends = (fixed == 1).then_some(reach);
            let far = if fixed == 1 { FAR } else { HAND_FAR };
            let map_far = if fixed == 1 { SIDE_MAP_FAR } else { HAND_MAP_FAR };
            let expected: Vec<usize> = bytes[..rows].iter().map(|&column| usize::from(column)).collect();
            let path = cheapest_path(&path_cost(edge_across(&colors, reach), &strip, reach, extent, far, map_far, map.as_ref()), 2 * reach + 1, ends, ends);
            assert_eq!(path, expected, "case {cases}");
            bytes = &bytes[rows..];
        }
        cases += 1;
    }
    assert_eq!(no_map_cases, 8);
    assert_eq!(cases, 11);
}

#[test]
fn a_side_follows_the_edge_and_keeps_its_ends() {
    let (first, second) = (at(300., 200.), at(200. + 100. * 0.6, 200. + 100. * 0.8));
    for distance in [16., 48., 90.] {
        let mut trace = EdgeTrace::side(first, second, distance, EXTENT, vec![first, at(290., 250.), second]);
        assert_eq!(trace.points()[1], at(290., 250.), "the last line shows until the first answer");
        let solves = settle(&mut trace, disc);
        assert!(trace.is_settled());
        assert_eq!(solves, if distance > 16. { 2 } else { 1 });
        let points = trace.points();
        assert!((points[0].x - first.x).abs() < 1e-3 && (points[points.len() - 1].y - second.y).abs() < 1e-3);
        assert!(points.iter().all(|point| from_disc(*point) < 1.5), "{distance}");
        assert!(points.windows(2).all(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y) < 4.));
    }
    let short = EdgeTrace::side(at(5., 5.), at(7., 5.), 16., EXTENT, Vec::new());
    assert!(short.is_settled());
    assert_eq!(short.points(), [at(5., 5.), at(6., 5.), at(7., 5.)]);
}

#[test]
fn a_plain_picture_leaves_the_line_straight() {
    let mut trace = EdgeTrace::side(at(60., 60.), at(400., 200.), 32., EXTENT, Vec::new());
    settle(&mut trace, |_, _| 0.);
    assert!(trace.points().iter().all(|p| ((p.x - 60.) * 140. - (p.y - 60.) * 340.).abs() < 0.5));
    let corner = corner_strip(at(33., 44.), 16.);
    assert_eq!(snapped_corner(&corner, &sampled(&corner, |_, _| 0.), EXTENT, 16., None), at(33., 44.));
}

#[test]
fn a_long_side_solves_in_bounded_windows() {
    let (first, second) = (at(0., 80.), at(9000., 80.));
    let mut trace = EdgeTrace::side(first, second, 16., [10000, 500], Vec::new());
    let mut windows = 0;
    while let Some(strip) = trace.strip() {
        assert!(strip.rows.len() <= WINDOW);
        trace.solve(&strip, &sampled(&strip, |_, y| soft(y - 83.)), None);
        windows += 1;
    }
    assert!(windows > 5);
    let points = trace.points();
    assert!(points.iter().filter(|p| (p.y - 83.).abs() < 1.5).count() > points.len() * 9 / 10);
}

#[test]
fn a_placed_point_moves_to_the_strongest_edge_near_it() {
    for (distance, tapped, reference) in [
        (16., at(57., 84.), at(60., 84.)), (16., at(57., 77.), at(61., 80.)), (16., at(58., 81.), at(60., 82.)),
        (40., at(57., 84.), at(60.75, 81.5)), (40., at(63., 77.), at(61.75, 80.75)), (40., at(58., 81.), at(60.5, 81.)),
    ] {
        let strip = corner_strip(tapped, distance);
        assert_eq!(corner_center(&strip), tapped);
        assert_eq!(snapped_corner(&strip, &sampled(&strip, square), EXTENT, distance, None), reference);
    }
}

#[test]
fn a_hand_line_solved_while_drawing_matches_one_solved_at_the_end() {
    let hand = arc(0., 5.5, 900, |angle| 103. + 5. * (angle * 7.).sin());
    for distance in [16., 40.] {
        let mut late = EdgeTrace::hand(distance, EXTENT);
        late.follow(&hand);
        late.lift();
        settle(&mut late, disc);
        let mut live = EdgeTrace::hand(distance, EXTENT);
        let mut kept = Vec::new();
        for end in (3..=hand.len()).step_by(9).chain([hand.len()]) {
            live.follow(&hand[..end]);
            if end % 2 == 0 && let Some(strip) = live.strip() { live.solve(&strip, &sampled(&strip, disc), None); }
            assert!(live.settled.starts_with(&kept), "settled points stay");
            kept.clone_from(&live.settled);
            let (shown, hand) = (live.points(), hand[end - 1]);
            let tip = shown[shown.len() - 1];
            assert!((tip.x - hand.x).hypot(tip.y - hand.y) < distance * 1.5, "the line reaches the pointer");
        }
        assert!(distance > 16. || !kept.is_empty());
        live.lift();
        settle(&mut live, disc);
        assert!(live.is_settled() && late.is_settled());
        let (live, late) = (live.points(), late.points());
        assert!(live.iter().filter(|point| from_disc(**point) < 1.5).count() > live.len() * 95 / 100);
        let near = |point: &Point| late.iter().any(|other| (other.x - point.x).hypot(other.y - point.y) < 1.);
        assert!(live.iter().filter(|point| near(point)).count() > live.len() * 98 / 100);
    }
}

#[test]
fn an_answer_for_another_line_changes_nothing() {
    let mut trace = EdgeTrace::preview(at(300., 200.), at(200., 300.), 16., EXTENT);
    let other = EdgeTrace::preview(at(300., 210.), at(200., 300.), 16., EXTENT).strip().unwrap();
    trace.solve(&other, &sampled(&other, disc), None);
    assert!(!trace.is_settled());
    assert_eq!(trace.settled, []);
}

#[test]
fn a_subject_cut_off_by_the_page_keeps_the_line_on_the_border() {
    let extent = [320, 240];
    let subject = |x: f32, y: f32| {
        if x > 180. || y < 40. { return 0.; }
        if (x - 14.).abs() < 2. || (y - 226.).abs() < 2. { 0.4 } else { 1. }
    };
    let left_hand: Vec<Point> = (0..=160).map(|step| {
        let t = step as f32 / 160.;
        at(4. + 3. * (t * 14.).sin(), 60. + 160. * t)
    }).collect();
    let bottom_hand: Vec<Point> = (0..=140).map(|step| {
        let t = step as f32 / 140.;
        at(20. + 140. * t, 236. - 3. * (t * 12.).sin())
    }).collect();
    for distance in [16., 40.] {
        let mut left = EdgeTrace::hand(distance, extent);
        left.follow(&left_hand);
        left.lift();
        settle(&mut left, subject);
        let points = left.points();
        let on_border = points.iter().filter(|point| point.x.abs() < 1.5).count();
        assert!(on_border > points.len() * 95 / 100, "left border at distance {distance}: {on_border}/{}", points.len());

        let mut bottom = EdgeTrace::hand(distance, extent);
        bottom.follow(&bottom_hand);
        bottom.lift();
        settle(&mut bottom, subject);
        let points = bottom.points();
        let on_border = points.iter().filter(|point| (point.y - 240.).abs() < 1.5).count();
        assert!(on_border > points.len() * 95 / 100, "bottom border at distance {distance}: {on_border}/{}", points.len());
    }
    for (tapped, expected) in [
        (at(4., 120.), at(0., 120.)),
        (at(316., 120.), at(320., 120.)),
        (at(160., 4.), at(160., 0.)),
        (at(160., 236.), at(160., 240.)),
    ] {
        let strip = corner_strip(tapped, 16.);
        assert_eq!(snapped_corner(&strip, &sampled(&strip, subject), extent, 16., None), expected);
    }
}

#[test]
fn a_hand_line_holds_the_edge_at_small_snap_distance() {
    let picture = |_: f32, y: f32| soft(y - 100.);
    let line: Vec<Point> = (0..=80).map(|step| at(60. + step as f32 * 2., 105.5)).collect();
    let mut trace = EdgeTrace::hand(6., EXTENT);
    trace.follow(&line);
    trace.lift();
    let strip = trace.strip().unwrap();
    let colors = sampled(&strip, picture);
    let scaled = cheapest_path(&path_cost(edge_across(&colors, trace.reach), &strip, trace.reach, EXTENT, 1.4, 1.4, None), 2 * trace.reach + 1, None, None);
    let scaled_miss: f32 = strip.rows.iter().zip(&scaled).map(|([_, y, _, ny], &col)| {
        let away = (col as f32 - trace.reach as f32) * strip.spacing;
        (y + ny * away - 100.).abs()
    }).sum::<f32>() / scaled.len() as f32;
    assert!(scaled_miss > 3.5, "1.4 weight misses an ordinary hand at Snap distance 6: {scaled_miss}");

    trace.solve(&strip, &colors, None);
    assert!(trace.is_settled());
    let held_miss: f32 = trace.points().iter().map(|p| (p.y - 100.).abs()).sum::<f32>() / trace.points().len() as f32;
    assert!(held_miss < 1.5, "0.5 holds the edge at Snap distance 6: {held_miss}");
}

#[test]
fn a_polygon_side_holds_a_curved_edge_at_small_snap_distance() {
    let half = 20f32.to_radians();
    let first = at(200. + 100. * (-half).cos(), 200. + 100. * (-half).sin());
    let second = at(200. + 100. * half.cos(), 200. + 100. * half.sin());
    let mut side = EdgeTrace::side(first, second, 6., EXTENT, Vec::new());
    let strip = side.strip().unwrap();
    let colors = sampled(&strip, disc);
    let cut = cheapest_path(&path_cost(edge_across(&colors, side.reach), &strip, side.reach, EXTENT, 1.4, 1.4, None), 2 * side.reach + 1, Some(side.reach), Some(side.reach));
    let cut_miss = strip.rows.iter().zip(&cut).map(|([x, y, nx, ny], &col)| {
        let away = (col as f32 - side.reach as f32) * strip.spacing;
        from_disc(at(x + nx * away, y + ny * away))
    }).fold(0f32, f32::max);
    assert!(cut_miss > 4., "1.4 weight cuts across the curved edge: {cut_miss}");

    side.solve(&strip, &colors, None);
    assert!(side.is_settled());
    let side_miss = side.points().iter().map(|&p| from_disc(p)).fold(0f32, f32::max);
    assert!(side_miss < 1.5, "side at 0.35 holds the curved edge: {side_miss}");

    let mut preview = EdgeTrace::preview(first, second, 6., EXTENT);
    settle(&mut preview, disc);
    assert_eq!(preview.points(), side.points());
}

fn horizontal_map(width: u32, height: u32, origin: [f32; 2], scale: [f32; 2], target_y: f32) -> EdgeMap {
    let mut cells = vec![0u8; (width as usize) * (height as usize)];
    for cy in 0..height {
        let doc_y = origin[1] + (cy as f32 + 0.5) / scale[1] - 0.5;
        let v = ((-(doc_y - target_y).powi(2) / (2. * 1.2 * 1.2)).exp() * 255.).round().clamp(0., 255.) as u8;
        for cx in 0..width {
            cells[(cy * width + cx) as usize] = v;
        }
    }
    EdgeMap::new(cells, width, height, origin, scale).unwrap()
}

#[test]
fn edge_map_bilinear_lookup_and_crop_bounds() {
    let map = EdgeMap::new(vec![0, 100, 200, 255], 2, 2, [40., 60.], [0.5, 0.25]).unwrap();
    assert_eq!(map.cell_size(), [2., 4.]);
    assert!(map.fits_distance(4.));
    assert!(!map.fits_distance(3.9));
    assert!(map.covers_region([40, 60, 4, 8]));
    assert!(!map.covers_region([39, 60, 4, 8]));
    assert!(!map.covers_region([40, 60, 5, 8]));
    assert!((map.sample(40.5, 61.5).unwrap() - 0.).abs() < 1e-6);
    assert!((map.sample(42.5, 65.5).unwrap() - 1.).abs() < 1e-6);
    assert!((map.sample(41.5, 63.5).unwrap() - (0. + 100. + 200. + 255.) / (4. * 255.)).abs() < 1e-5);
    assert!(map.sample(39.5, 60.).is_some());
    assert!(map.sample(39., 60.).is_none());
    assert!(map.sample(44., 60.).is_none());
    assert!(map.sample(41., 59.).is_none());
    assert!(map.sample(41., 68.).is_none());

    assert!(EdgeMap::new(vec![0; 16], 4, 4, [0., 0.], [1., 1.]).is_none());
    assert!(EdgeMap::new(Vec::new(), 0, 0, [0., 0.], [1., 1.]).is_none());
    assert!(EdgeMap::new(vec![255; 3], 2, 2, [0., 0.], [1., 1.]).is_none());
}

#[test]
fn a_map_moves_the_line_from_a_strong_inner_line_to_the_weaker_rim() {
    let picture = |_: f32, y: f32| {
        if y < 100. { 0. } else if y < 108. { 0.28 } else { 1. }
    };
    let map = horizontal_map(300, 200, [0., 0.], [1., 1.], 100.);
    let line: Vec<Point> = (0..=80).map(|step| at(60. + step as f32 * 2., 104.)).collect();

    let mut plain_hand = EdgeTrace::hand(16., [300, 200]);
    plain_hand.follow(&line);
    plain_hand.lift();
    settle(&mut plain_hand, picture);
    let plain_y = plain_hand.points().iter().map(|p| p.y).sum::<f32>() / plain_hand.points().len() as f32;
    assert!((plain_y - 108.).abs() < 1.5, "without map the strong inner line wins: {plain_y}");

    let mut guided_hand = EdgeTrace::hand(16., [300, 200]);
    guided_hand.follow(&line);
    guided_hand.lift();
    settle_with(&mut guided_hand, picture, Some(&map));
    let guided_y = guided_hand.points().iter().map(|p| p.y).sum::<f32>() / guided_hand.points().len() as f32;
    assert!((guided_y - 100.).abs() < 1.5, "with map the weaker rim wins: {guided_y}");

    let mut plain_side = EdgeTrace::side(at(60., 104.), at(220., 104.), 16., [300, 200], Vec::new());
    settle(&mut plain_side, picture);
    let mut guided_side = EdgeTrace::side(at(60., 104.), at(220., 104.), 16., [300, 200], Vec::new());
    settle_with(&mut guided_side, picture, Some(&map));
    let mid_plain = plain_side.points()[plain_side.points().len() / 2].y;
    let mid_guided = guided_side.points()[guided_side.points().len() / 2].y;
    assert!((mid_plain - 108.).abs() < 1.5, "plain side picks inner line: {mid_plain}");
    assert!((mid_guided - 100.).abs() < 1.5, "guided side picks rim: {mid_guided}");

    let corner = corner_strip(at(140., 104.), 16.);
    let colors = sampled(&corner, picture);
    let plain_corner = snapped_corner(&corner, &colors, [300, 200], 16., None);
    let guided_corner = snapped_corner(&corner, &colors, [300, 200], 16., Some(&map));
    assert!((plain_corner.y - 108.).abs() < 1.5, "plain corner picks inner line: {plain_corner:?}");
    assert!((guided_corner.y - 100.).abs() < 1.5, "guided corner picks rim: {guided_corner:?}");
}

#[test]
fn a_row_crossing_the_maps_end_uses_colors_only() {
    let picture = |_: f32, y: f32| {
        if y < 100. { 0. } else if y < 108. { 0.28 } else { 1. }
    };
    let crop = horizontal_map(120, 140, [40., 40.], [1., 1.], 100.);
    let line: Vec<Point> = (0..=100).map(|step| at(50. + step as f32 * 2., 104.)).collect();

    let mut trace = EdgeTrace::hand(16., [300, 200]);
    trace.follow(&line);
    trace.lift();
    settle_with(&mut trace, picture, Some(&crop));
    let pts = trace.points();
    let inside: Vec<f32> = pts.iter().filter(|p| p.x >= 70. && p.x <= 130.).map(|p| p.y).collect();
    let outside: Vec<f32> = pts.iter().filter(|p| p.x >= 180. && p.x <= 230.).map(|p| p.y).collect();
    let inside_mean = inside.iter().sum::<f32>() / inside.len() as f32;
    let outside_mean = outside.iter().sum::<f32>() / outside.len() as f32;
    assert!((inside_mean - 100.).abs() < 1.5, "inside crop follows map rim: {inside_mean}");
    assert!((outside_mean - 108.).abs() < 1.5, "past crop end uses colors only: {outside_mean}");

    let half = 20f32.to_radians();
    let first = at(200. + 100. * (-half).cos(), 200. + 100. * (-half).sin());
    let second = at(200. + 100. * half.cos(), 200. + 100. * half.sin());
    let away_map = horizontal_map(80, 80, [0., 0.], [1., 1.], 40.);
    let mut with_away_map = EdgeTrace::side(first, second, 6., EXTENT, Vec::new());
    settle_with(&mut with_away_map, disc, Some(&away_map));
    let mut plain = EdgeTrace::side(first, second, 6., EXTENT, Vec::new());
    settle(&mut plain, disc);
    assert_eq!(with_away_map.points(), plain.points());
}

#[test]
fn an_empty_map_changes_nothing() {
    assert!(EdgeMap::new(vec![0u8; 500 * 500], 500, 500, [0., 0.], [1., 1.]).is_none());
    assert!(EdgeMap::new(Vec::new(), 0, 0, [0., 0.], [1., 1.]).is_none());
    let away = horizontal_map(300, 200, [0., 0.], [1., 1.], 10.);
    let (first, second) = (at(60., 120.), at(220., 120.));
    let mut plain = EdgeTrace::side(first, second, 16., [300, 200], Vec::new());
    settle(&mut plain, |_, y| soft(y - 124.));
    let mut quiet = EdgeTrace::side(first, second, 16., [300, 200], Vec::new());
    settle_with(&mut quiet, |_, y| soft(y - 124.), Some(&away));
    assert_eq!(quiet.points(), plain.points());
}

#[test]
fn the_closing_pass_uses_the_map_and_distance_weights_follow_map_confidence() {
    let picture = |_: f32, y: f32| {
        if y < 100. { 0. } else if y < 103. { 0.28 } else { 1. }
    };
    let map = horizontal_map(300, 200, [0., 0.], [1., 1.], 100.);
    let mut coarse = EdgeTrace::side(at(60., 101.5), at(220., 101.5), 48., [300, 200], Vec::new());
    let first_strip = coarse.strip().unwrap();
    assert!(first_strip.spacing > 1.);
    coarse.solve(&first_strip, &sampled(&first_strip, picture), Some(&map));
    let second_strip = coarse.strip().unwrap();
    let second_colors = sampled(&second_strip, picture);
    let mut with_map = coarse.clone();
    let mut without_map = coarse;
    with_map.solve(&second_strip, &second_colors, Some(&map));
    without_map.solve(&second_strip, &second_colors, None);
    let mid_with = with_map.points()[with_map.points().len() / 2].y;
    let mid_without = without_map.points()[without_map.points().len() / 2].y;
    assert!((mid_with - 100.).abs() < 1.5, "closing pass keeps map rim: {mid_with}");
    assert!((mid_without - 103.).abs() < 1.5, "closing pass without map shifts to stronger inner line: {mid_without}");

    let flat_far = |_: f32, y: f32| soft(y - 109.);
    let half_sure = {
        let mut cells = vec![0u8; 300 * 200];
        let level = (0.15 * 255.0f32).round() as u8;
        for cx in 0..300 { cells[109 * 300 + cx] = level; }
        EdgeMap::new(cells, 300, 200, [0., 0.], [1., 1.]).unwrap()
    };
    let side = EdgeTrace::side(at(60., 100.), at(220., 100.), 10., [300, 200], Vec::new());
    let strip = side.strip().unwrap();
    let colors = sampled(&strip, flat_far);
    let c_plain = path_cost(edge_across(&colors, side.reach), &strip, side.reach, [300, 200], FAR, FAR, Some(&half_sure));
    let c_mapped = path_cost(edge_across(&colors, side.reach), &strip, side.reach, [300, 200], FAR, SIDE_MAP_FAR, Some(&half_sure));
    let outer = side.reach * 2;
    let expected_q = (f32::from((0.15 * 255.0f32).round() as u8) / 255. / MAP_SURE).clamp(0., 1.);
    assert!((c_mapped[outer] - c_plain[outer] - (SIDE_MAP_FAR - FAR) * expected_q).abs() < 1e-4);

    let map_at_edge = horizontal_map(300, 200, [0., 0.], [1., 1.], 109.);
    let corner = corner_strip(at(140., 100.), 20.);
    let colors = sampled(&corner, flat_far);
    let c_plain = snapped_corner(&corner, &colors, [300, 200], 20., None);
    let c_mapped = snapped_corner(&corner, &colors, [300, 200], 20., Some(&map_at_edge));
    assert!((c_plain.y - 109.).abs() < 1.5, "plain corner at 0.8 reaches +9: {c_plain:?}");
    assert!((c_mapped.y - 100.).abs() < 1.5, "mapped corner at 1.5 stays near tap: {c_mapped:?}");

    let coarse_map = horizontal_map(50, 40, [0., 0.], [0.125, 0.125], 99.5);
    let mut zoomed_side = EdgeTrace::side(at(60., 104.), at(220., 104.), 6., [300, 200], Vec::new());
    let mut plain_side = EdgeTrace::side(at(60., 104.), at(220., 104.), 6., [300, 200], Vec::new());
    settle_with(&mut zoomed_side, picture, Some(&coarse_map));
    settle(&mut plain_side, picture);
    assert_eq!(zoomed_side.points(), plain_side.points());

    let zoomed_corner = corner_strip(at(140., 104.), 6.);
    let zcolors = sampled(&zoomed_corner, picture);
    assert_eq!(
        snapped_corner(&zoomed_corner, &zcolors, [300, 200], 6., Some(&coarse_map)),
        snapped_corner(&zoomed_corner, &zcolors, [300, 200], 6., None),
    );
}

#[test]
fn a_tap_on_a_blank_margin_near_the_page_edge_matches_without_a_map() {
    let extent = [320, 240];
    let far_map = horizontal_map(320, 240, [0., 0.], [1., 1.], 200.);
    let strip = corner_strip(at(7., 100.), 16.);
    let blank = sampled(&strip, |_, _| 0.);
    let plain = snapped_corner(&strip, &blank, extent, 16., None);
    let with_map = snapped_corner(&strip, &blank, extent, 16., Some(&far_map));
    assert_eq!(plain, at(0., 100.));
    assert_eq!(with_map, plain);

    let faint = sampled(&strip, |x, _| if x > 10. { 0.02 } else { 0. });
    assert_eq!(
        snapped_corner(&strip, &faint, extent, 16., Some(&far_map)),
        snapped_corner(&strip, &faint, extent, 16., None),
    );
}

#[test]
fn corner_rejects_coarse_map_at_real_distance_even_when_rounded_radius_fits() {
    let competing = |_: f32, y: f32| {
        if y < 101. { 0. } else if y < 106. { 0.35 } else { 1. }
    };
    let coarse_map = horizontal_map(50, 40, [0., 0.], [0.125, 0.125], 101.);

    let at_seven = corner_strip(at(140., 104.), 7.);
    let colors_seven = sampled(&at_seven, competing);
    let plain_seven = snapped_corner(&at_seven, &colors_seven, [300, 200], 7., None);
    let mapped_seven = snapped_corner(&at_seven, &colors_seven, [300, 200], 7., Some(&coarse_map));
    assert_eq!(
        mapped_seven, plain_seven,
        "at Snap distance 7 with 8 px cells, corner must reject map and match colors-only"
    );

    let at_eight = corner_strip(at(140., 104.), 8.);
    let colors_eight = sampled(&at_eight, competing);
    let plain_eight = snapped_corner(&at_eight, &colors_eight, [300, 200], 8., None);
    let mapped_eight = snapped_corner(&at_eight, &colors_eight, [300, 200], 8., Some(&coarse_map));
    assert!(
        mapped_eight.y <= plain_eight.y - 2.,
        "at Snap distance 8 with 8 px cells, corner must admit map: plain={plain_eight:?} mapped={mapped_eight:?}"
    );
}
