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

fn settle(trace: &mut EdgeTrace, picture: impl Fn(f32, f32) -> f32) -> usize {
    let mut solves = 0;
    while let Some(strip) = trace.strip() {
        trace.solve(&strip, &sampled(&strip, &picture));
        solves += 1;
    }
    solves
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
    while !bytes.is_empty() {
        let [rows, reach, fixed, width, height, _] = std::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]) as usize);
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
        let ends = (fixed == 1).then_some(reach);
        let far = if fixed == 1 { FAR } else { HAND_FAR };
        let mut strength = edge_across(&colors, reach);
        add_border(&mut strength, &strip, reach, [width as u32, height as u32]);
        let path = cheapest_path(&path_cost(strength, reach, far), 2 * reach + 1, ends, ends);
        bytes = &bytes[color_start + cells * 3..];
        assert!(path.iter().eq(bytes[..rows].iter().map(|&column| usize::from(column)).collect::<Vec<_>>().iter()), "case {cases}");
        bytes = &bytes[rows..];
        cases += 1;
    }
    assert_eq!(cases, 8);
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
    assert_eq!(snapped_corner(&corner, &sampled(&corner, |_, _| 0.), EXTENT), at(33., 44.));
}

#[test]
fn a_long_side_solves_in_bounded_windows() {
    let (first, second) = (at(0., 80.), at(9000., 80.));
    let mut trace = EdgeTrace::side(first, second, 16., [10000, 500], Vec::new());
    let mut windows = 0;
    while let Some(strip) = trace.strip() {
        assert!(strip.rows.len() <= WINDOW);
        trace.solve(&strip, &sampled(&strip, |_, y| soft(y - 83.)));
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
        assert_eq!(snapped_corner(&strip, &sampled(&strip, square), EXTENT), reference);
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
            if end % 2 == 0 && let Some(strip) = live.strip() { live.solve(&strip, &sampled(&strip, disc)); }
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
    trace.solve(&other, &sampled(&other, disc));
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
        assert_eq!(snapped_corner(&strip, &sampled(&strip, subject), extent), expected);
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
    let mut strength = edge_across(&colors, trace.reach);
    add_border(&mut strength, &strip, trace.reach, EXTENT);
    let scaled = cheapest_path(&path_cost(strength, trace.reach, 1.4), 2 * trace.reach + 1, None, None);
    let scaled_miss: f32 = strip.rows.iter().zip(&scaled).map(|([_, y, _, ny], &col)| {
        let away = (col as f32 - trace.reach as f32) * strip.spacing;
        (y + ny * away - 100.).abs()
    }).sum::<f32>() / scaled.len() as f32;
    assert!(scaled_miss > 3.5, "1.4 weight misses an ordinary hand at Snap distance 6: {scaled_miss}");

    trace.solve(&strip, &colors);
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
    let mut strength = edge_across(&colors, side.reach);
    add_border(&mut strength, &strip, side.reach, EXTENT);
    let cut = cheapest_path(&path_cost(strength, side.reach, 1.4), 2 * side.reach + 1, Some(side.reach), Some(side.reach));
    let cut_miss = strip.rows.iter().zip(&cut).map(|([x, y, nx, ny], &col)| {
        let away = (col as f32 - side.reach as f32) * strip.spacing;
        from_disc(at(x + nx * away, y + ny * away))
    }).fold(0f32, f32::max);
    assert!(cut_miss > 4., "1.4 weight cuts across the curved edge: {cut_miss}");

    side.solve(&strip, &colors);
    assert!(side.is_settled());
    let side_miss = side.points().iter().map(|&p| from_disc(p)).fold(0f32, f32::max);
    assert!(side_miss < 1.5, "side at 0.35 holds the curved edge: {side_miss}");

    let mut preview = EdgeTrace::preview(first, second, 6., EXTENT);
    settle(&mut preview, disc);
    assert_eq!(preview.points(), side.points());
}
