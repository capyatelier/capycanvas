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

#[test]
fn stored_strips_give_the_reference_paths() {
    let mut bytes = include_bytes!("fixtures/edge_strips.bin").as_slice();
    let mut cases = 0;
    while !bytes.is_empty() {
        let [rows, reach, fixed, _] = std::array::from_fn(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]) as usize);
        let cells = rows * (2 * (reach + MARGIN) + 1);
        let colors: Vec<Color> = bytes[8..8 + cells * 3].as_chunks::<3>().0.iter()
            .map(|&[l, a, b]| [f32::from(l), f32::from(a) - 128., f32::from(b) - 128., 100.]).collect();
        let ends = (fixed == 1).then_some(reach);
        let path = cheapest_path(&path_cost(edge_across(&colors, reach), reach), 2 * reach + 1, ends, ends);
        bytes = &bytes[8 + cells * 3..];
        assert!(path.iter().eq(bytes[..rows].iter().map(|&column| usize::from(column)).collect::<Vec<_>>().iter()), "case {cases}");
        bytes = &bytes[rows..];
        cases += 1;
    }
    assert_eq!(cases, 6);
}

#[test]
fn a_side_follows_the_edge_and_keeps_its_ends() {
    let (first, second) = (at(300., 200.), at(200. + 100. * 0.6, 200. + 100. * 0.8));
    for distance in [16., 48., 90.] {
        let mut trace = EdgeTrace::side(first, second, distance, vec![first, at(290., 250.), second]);
        assert_eq!(trace.points()[1], at(290., 250.), "the last line shows until the first answer");
        let solves = settle(&mut trace, disc);
        assert!(trace.is_settled());
        assert_eq!(solves, if distance > 16. { 2 } else { 1 });
        let points = trace.points();
        assert!((points[0].x - first.x).abs() < 1e-3 && (points[points.len() - 1].y - second.y).abs() < 1e-3);
        assert!(points.iter().all(|point| from_disc(*point) < 1.5), "{distance}");
        assert!(points.windows(2).all(|pair| (pair[1].x - pair[0].x).hypot(pair[1].y - pair[0].y) < 4.));
    }
    let short = EdgeTrace::side(at(5., 5.), at(7., 5.), 16., Vec::new());
    assert!(short.is_settled());
    assert_eq!(short.points(), [at(5., 5.), at(6., 5.), at(7., 5.)]);
}

#[test]
fn a_plain_picture_leaves_the_line_straight() {
    let mut trace = EdgeTrace::side(at(10., 10.), at(400., 200.), 32., Vec::new());
    settle(&mut trace, |_, _| 0.);
    assert!(trace.points().iter().all(|p| ((p.x - 10.) * 190. - (p.y - 10.) * 390.).abs() < 0.5));
    let corner = corner_strip(at(33., 44.), 16.);
    assert_eq!(snapped_corner(&corner, &sampled(&corner, |_, _| 0.)), at(33., 44.));
}

#[test]
fn a_long_side_solves_in_bounded_windows() {
    let (first, second) = (at(0., 80.), at(9000., 80.));
    let mut trace = EdgeTrace::side(first, second, 16., Vec::new());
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
        assert_eq!(snapped_corner(&strip, &sampled(&strip, square)), reference);
    }
}

#[test]
fn a_hand_line_solved_while_drawing_matches_one_solved_at_the_end() {
    let hand = arc(0., 5.5, 900, |angle| 103. + 5. * (angle * 7.).sin());
    for distance in [16., 40.] {
        let mut late = EdgeTrace::hand(distance);
        late.follow(&hand);
        late.lift();
        settle(&mut late, disc);
        let mut live = EdgeTrace::hand(distance);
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
    let mut trace = EdgeTrace::preview(at(300., 200.), at(200., 300.), 16.);
    let other = EdgeTrace::preview(at(300., 210.), at(200., 300.), 16.).strip().unwrap();
    trace.solve(&other, &sampled(&other, disc));
    assert!(!trace.is_settled());
    assert_eq!(trace.settled, []);
}
