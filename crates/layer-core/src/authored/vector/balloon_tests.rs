use super::*;
use crate::authored::{
    Affine64, PortableId, Resource,
    vector::{
        Anchor, AnchorKind, Cap, Fill, FillRule, ItemId, Join, Paint, PaintEntry, PathGeometry,
        PathItem, Record, Slot, Stroke, Style, Subpath, VectorChunk, VectorObject,
        region::{flatten_geometry, normalize_shape},
    },
};
use crate::color::RgbColor;
use crate::package::{
    ImmutableBacking,
    codec::{OpenOutcome, PreparedPackage, open},
    text_result::encode_result,
    vector_records::{Reading, decode_chunk, encode_chunk},
};
use crate::{Document, DocumentNames, Editor};
use std::collections::BTreeSet;
use std::sync::{Arc, atomic::AtomicBool};

fn balloon_style() -> Arc<Style> {
    let mut stroke = Stroke::new(Paint::color(RgbColor::BLACK), 4.0);
    (stroke.cap, stroke.join) = (Cap::Round, Join::Round);
    Arc::new(Style::new(vec![
        PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::WHITE), unknown: None }),
        PaintEntry::Stroke(stroke),
    ]))
}

fn open_line(p0: [f64; 2], p1: [f64; 2]) -> Arc<PathGeometry> {
    Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner(p0), Anchor::corner(p1)], false)]).unwrap())
}

fn curved_line(p0: [f64; 2], mid: [f64; 2], p1: [f64; 2]) -> Arc<PathGeometry> {
    let c0 = [(mid[0] - p0[0]) * (2.0 / 3.0), (mid[1] - p0[1]) * (2.0 / 3.0)];
    let c1 = [(mid[0] - p1[0]) * (2.0 / 3.0), (mid[1] - p1[1]) * (2.0 / 3.0)];
    Arc::new(PathGeometry::new(vec![Subpath::new(&[
        Anchor::new(p0, [0.0; 2], c0, AnchorKind::CORNER),
        Anchor::new(p1, c1, [0.0; 2], AnchorKind::CORNER),
    ], false)]).unwrap())
}

fn drawn_with_hole() -> (Arc<PathGeometry>, FillRule) {
    let outer = [[0.0, 0.0], [160.0, 0.0], [160.0, 100.0], [0.0, 100.0]].map(Anchor::corner);
    let hole = [[55.0, 30.0], [105.0, 30.0], [105.0, 70.0], [55.0, 70.0]].map(Anchor::corner);
    (Arc::new(PathGeometry::new(vec![Subpath::new(&outer, true), Subpath::new(&hole, true)]).unwrap()), FillRule::EvenOdd)
}

fn make_story(text: &str) -> Story {
    Story::plain(text, FontDescriptor::new(vec![Arc::from("Sans")]), CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap()
}

fn make_result(text: &str, fit: f64) -> TextResult {
    let outline = TextOutline {
        rule: FillRule::NonZero,
        contours: std::sync::Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([OutlineSegment::Line([24.0, 0.0]), OutlineSegment::Line([24.0, 14.0]), OutlineSegment::Line([0.0, 14.0])]),
        }]),
    };
    TextResult {
        consumed: TextRange::new(0, text.len() as u64),
        faces: Box::default(), fragments: Box::default(), clusters: Box::default(),
        playback: TextPlayback {
            stamp: ResultStamp { mode: ResultMode::SourceOutlines, composer: Arc::from(""), shaper: Arc::from(""), unicode: Arc::from(""), data_hash: None },
            outlines: Box::from([outline]),
            instances: Box::from([ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() }]),
            ink: Box::from([ResultDraw::Shape {
                coverage: Box::from([CoverageRef::Instance(0)]),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
            }]),
            silhouette: Box::from([CoverageRef::Instance(0)]),
        },
        fit, hints: Box::default(), unknown_ignorable: Box::default(),
    }
}

fn area_frame(part_key: u64, fit: Option<FrameFit>) -> Frame {
    Frame { fit, ..Frame::area(vec![Region { operands: Box::from([Operand::Linked { link: 0, part_key }]), padding: Padding::Disk(8.0) }]) }
}

fn eval_rings(geo: &PathGeometry, rule: FillRule) -> Vec<Ring> {
    let mut edge = 1u32;
    let flat = flatten_geometry(geo, rule, |p| p, 0.1, &mut edge);
    normalize_shape(&flat.rings, flat.rule)
}

fn eval_area(geo: &PathGeometry, rule: FillRule) -> f64 { eval_rings(geo, rule).iter().map(Ring::signed_area).sum() }
fn body_contains(geo: &PathGeometry, rule: FillRule, pt: [f64; 2]) -> bool { point_in_rings(pt, &eval_rings(geo, rule)) }
fn translate(tx: f64, ty: f64) -> Affine64 { Affine64([1.0, 0.0, 0.0, 1.0, tx, ty]) }

#[test]
fn resolved_attachments_and_centerlines_follow_spec_rules() {
    let ellipse = BalloonBody { key: 1, frame: [20.0, 40.0, 160.0, 100.0], rotation: 0.0, pin: [100.0, 90.0], scale: 1.0, kind: BalloonBodyKind::Ellipse };
    let top = ellipse.attachment(0.0).unwrap();
    assert!((top.point[0] - 100.0).abs() < 0.05 && (top.point[1] - 40.0).abs() < 0.05 && top.outward[1] < -0.99);
    let bottom = ellipse.attachment(0.5).unwrap();
    assert!((bottom.point[0] - 100.0).abs() < 0.05 && (bottom.point[1] - 140.0).abs() < 0.05 && bottom.outward[1] > 0.99);
    let (frac, nearest) = ellipse.nearest_attachment([100.0, 220.0]).unwrap();
    assert!((frac - 0.5).abs() < 1e-3 && dist2d(nearest.point, bottom.point) < 0.1);

    let rounded = BalloonBody { key: 1, frame: [0.0, 0.0, 100.0, 60.0], rotation: 0.0, pin: [50.0, 30.0], scale: 1.0, kind: BalloonBodyKind::RoundedRect([15.0; 4]) };
    assert!(dist2d(rounded.attachment(0.0).unwrap().point, [15.0, 0.0]) < 0.05);

    let r = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 120.0, 80.0], 0.0, None).unwrap();
    let cl = curved_line([60.0, 80.0], [90.0, 120.0], [110.0, 150.0]);
    let orig_out = cl.subpaths()[0].anchor(0).out_handle();
    let (r, tk) = r.add_tail(1, 0.5, cl, 20.0, BalloonTailKind::Pointed).unwrap();
    let grown = r.with_body_scales(&[(1, 1.5)]).unwrap();
    let res = grown.resolve_tail_centerline(grown.tail(tk).unwrap()).unwrap();
    let sp = &res.subpaths()[0];
    assert!(dist2d(sp.anchor(0).point(), grown.body(1).unwrap().attachment(0.5).unwrap().point) < 0.05);
    assert!(dist2d(sp.anchor(0).out_handle(), orig_out) < 0.05 && dist2d(sp.anchor(1).point(), [110.0, 150.0]) < 0.05);

    let (r2, b2) = grown.add_body(BalloonBodyKind::Ellipse, [220.0, 0.0, 100.0, 80.0], 0.0, None, 1.0).unwrap();
    let lcl = curved_line([120.0, 40.0], [170.0, 20.0], [220.0, 40.0]);
    let orig_in = lcl.subpaths()[0].anchor(1).in_handle();
    let (r3, lk) = r2.add_tail(1, 0.25, lcl, 16.0, BalloonTailKind::Link { other_body: b2, other_attach: 0.75, other_width: 14.0 }).unwrap();
    let moved = r3.edit_body(b2, |b| b.frame[0] += 40.0).unwrap();
    let lres = moved.resolve_tail_centerline(moved.tail(lk).unwrap()).unwrap();
    assert!(dist2d(lres.subpaths()[0].anchor(1).point(), moved.body(b2).unwrap().attachment(0.75).unwrap().point) < 0.05);
    assert!(dist2d(lres.subpaths()[0].anchor(1).in_handle(), orig_in) < 0.05);
}

#[test]
fn a_flipped_or_pulled_balloon_draws_its_mirrored_or_resized_outline() {
    let points = |body: &BalloonBody, by: Affine64| -> Vec<[f64; 2]> { body.outline().unwrap().0.segments().flat_map(|s| [by.map(s.from), by.map(s.point(0.5))]).collect() };
    let same = |a: &[[f64; 2]], b: &[[f64; 2]], what: &str| {
        assert_eq!(a.len(), b.len(), "{what}");
        for p in a { assert!(b.iter().any(|q| dist2d(*p, *q) < 0.05), "{what}: {p:?}"); }
    };
    let (geometry, rule) = drawn_with_hole();
    let kinds = [
        BalloonBodyKind::Ellipse, BalloonBodyKind::RoundedRect([8., 14., 20., 4.]),
        BalloonBodyKind::Burst { reps: 7, depth: 0.25, phase: 0.4 }, BalloonBodyKind::Cloud { reps: 9, depth: 0.7, phase: 0.4 },
        BalloonBodyKind::Wavy { reps: 5, depth: 0.3, phase: 0.4 }, BalloonBodyKind::Drawn { geometry, rule },
    ];
    let turn = |angle: f64, sx: f64, sy: f64| { let (s, c) = angle.sin_cos(); Affine64([c * sx, s * sx, -s * sy, c * sy, 40., -25.]) };
    for kind in kinds {
        for rotation in [0., 0.6, -2.] {
            let what = format!("{kind:?} turned {rotation}");
            let recipe = BalloonRecipe::single(kind.clone(), [20., 30., 160., 100.], rotation, Some([60., 70.])).unwrap().with_body_scales(&[(1, 1.25)]).unwrap();
            let (recipe, other) = recipe.add_body(BalloonBodyKind::Ellipse, [260., 40., 90., 70.], 0.3, None, 1.).unwrap();
            let (recipe, tail) = recipe.add_tail(1, 0.37, open_line([100., 100.], [120., 260.]), 18., BalloonTailKind::Pointed).unwrap();
            let (recipe, link) = recipe.add_tail(1, 0.2, open_line([180., 80.], [260., 80.]), 12., BalloonTailKind::Link { other_body: other, other_attach: 0.8, other_width: 9. }).unwrap();
            for flip in [turn(0., -1., 1.), turn(0., 1., -1.), turn(0.7, -1.5, 1.5), turn(-2.2, 1.5, -1.5)] {
                let flipped = recipe.transformed(flip).unwrap();
                flipped.evaluate().unwrap();
                assert_eq!(std::mem::discriminant(&flipped.bodies[0].kind), std::mem::discriminant(&kind), "{what}");
                for body in recipe.bodies.iter() { same(&points(body, flip), &points(flipped.body(body.key).unwrap(), Affine64::default()), &what); }
                for (key, body, at) in [(tail, 1, None), (link, 1, None), (link, other, Some(0.8))] {
                    let after = match flipped.tail(key).unwrap().kind { BalloonTailKind::Link { other_attach, .. } if at.is_some() => other_attach, _ => flipped.tail(key).unwrap().attach };
                    let before = recipe.body(body).unwrap().attachment(at.unwrap_or(recipe.tail(key).unwrap().attach)).unwrap().point;
                    assert!(dist2d(flipped.body(body).unwrap().attachment(after).unwrap().point, flip.map(before)) < 0.05, "{what}");
                }
            }
            let pull = Affine64([2., 0., 0., 1., 5., 0.]);
            let pulled = recipe.transformed(pull).unwrap();
            pulled.evaluate().unwrap();
            if rotation == 0. {
                assert_eq!(std::mem::discriminant(&pulled.bodies[0].kind), std::mem::discriminant(&kind), "{what}");
                assert_eq!(pulled.bodies[0].frame, [45., 30., 320., 100.], "{what}");
            } else {
                same(&points(&recipe.bodies[0], pull), &points(&pulled.bodies[0], Affine64::default()), &what);
            }
        }
    }
}

#[test]
fn every_body_with_every_tail_evaluates_cleanly_and_preserves_holes() {
    let (hole_geo, hole_rule) = drawn_with_hole();
    let bodies = [
        ("ellipse", BalloonBodyKind::Ellipse),
        ("rounded", BalloonBodyKind::RoundedRect([18.0; 4])),
        ("burst", BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 }),
        ("cloud", BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }),
        ("wavy", BalloonBodyKind::Wavy { reps: 8, depth: 0.15, phase: 0.0 }),
        ("drawn", BalloonBodyKind::Drawn { geometry: hole_geo, rule: hole_rule }),
    ];
    for (name, kind) in bodies {
        let base = BalloonRecipe::single(kind, [0.0, 0.0, 160.0, 100.0], 0.0, None).unwrap();
        let (bg, br) = base.evaluate().unwrap();
        let base_area = eval_area(&bg, br);
        assert!(base_area > 5000.0, "{name}");
        if name == "drawn" { assert!(!body_contains(&bg, br, [80.0, 50.0])); }

        let a_bot = base.body(1).unwrap().attachment(0.5).unwrap().point;
        let tip = [a_bot[0] + 50.0, a_bot[1] + 75.0];
        let (pointed, _) = base.add_tail(1, 0.5, open_line(a_bot, tip), 24.0, BalloonTailKind::Pointed).unwrap();
        let (pg, pr) = pointed.evaluate().unwrap();
        assert!(eval_area(&pg, pr) > base_area + 400.0 && body_contains(&pg, pr, [0.5 * (a_bot[0] + tip[0]), 0.5 * (a_bot[1] + tip[1])]), "{name}+pointed");
        if name == "drawn" { assert!(!body_contains(&pg, pr, [80.0, 50.0])); }
        if name == "ellipse" { assert!(pg.anchor_count() <= 10, "exact minimal anchors, got {}", pg.anchor_count()); }

        let (curved, _) = base.add_tail(1, 0.5, curved_line(a_bot, [a_bot[0] + 45.0, a_bot[1] + 35.0], [a_bot[0] + 10.0, a_bot[1] + 85.0]), 24.0, BalloonTailKind::Pointed).unwrap();
        let (cg, cr) = curved.evaluate().unwrap();
        assert!(eval_area(&cg, cr) > base_area + 400.0, "{name}+curved pointed");

        let rtip = [a_bot[0] + 55.0, a_bot[1] + 70.0];
        let (round, _) = base.add_tail(1, 0.5, curved_line(a_bot, [a_bot[0] + 30.0, a_bot[1] + 35.0], rtip), 18.0, BalloonTailKind::Round).unwrap();
        let (rg, rr) = round.evaluate().unwrap();
        assert!(eval_area(&rg, rr) > base_area + 800.0 && body_contains(&rg, rr, rtip), "{name}+round");

        let (bubbles, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 120.0]), 24.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap();
        let (bubg, bubr) = bubbles.evaluate().unwrap();
        assert!(body_contains(&bubg, bubr, [a_bot[0], a_bot[1] + 40.0]) && body_contains(&bubg, bubr, [a_bot[0], a_bot[1] + 120.0]) && !body_contains(&bubg, bubr, [a_bot[0], a_bot[1] + 60.0]), "{name}+bubbles");

        let (one_b, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 70.0]), 20.0, BalloonTailKind::Bubbles { count: 1, last_fraction: 0.5 }).unwrap();
        let (obg, obr) = one_b.evaluate().unwrap();
        assert!((eval_area(&obg, obr) - (base_area + std::f64::consts::PI * 25.0)).abs() < 2.0, "{name}+single bubble");

        if name == "cloud" {
            let (cb, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 90.0]), 22.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap();
            let (cbg, cbr) = cb.evaluate().unwrap();
            let rings = eval_rings(&cbg, cbr);
            assert_eq!(rings.len(), 4, "cloud + 3 cleared bubbles must remain 4 separate contours");
            let body_rings = eval_rings(&bg, br);
            let mut centers: Vec<([f64; 2], f64)> = rings.iter().filter(|r| r.signed_area() < 500.0).map(|r| {
                let b = rings_bounds(std::slice::from_ref(r)).unwrap();
                ([(b[0] + b[2]) * 0.5, (b[1] + b[3]) * 0.5], (b[2] - b[0]) * 0.5)
            }).collect();
            centers.sort_by(|a, b| a.0[1].total_cmp(&b.0[1]));
            let (c1, r1) = centers[0];
            assert!(min_dist_to_rings(c1, &body_rings) >= 2.0 * r1 - 0.25, "first cloud bubble must keep at least its own radius gap");
            assert!(((centers[1].0[1] - c1[1]) - (centers[2].0[1] - centers[1].0[1])).abs() < 0.5, "remaining bubbles must spread evenly to tip: {centers:?} a_bot={a_bot:?}");
            assert!((centers[2].0[1] - (a_bot[1] + 90.0)).abs() < 0.25);
        }

        let (with_b2, b2) = base.add_body(BalloonBodyKind::Ellipse, [240.0, 20.0, 140.0, 90.0], 0.0, None, 1.0).unwrap();
        let a_right = with_b2.body(1).unwrap().attachment(0.25).unwrap().point;
        let b_left = with_b2.body(b2).unwrap().attachment(0.75).unwrap().point;
        let (linked, _) = with_b2.add_tail(1, 0.25, open_line(a_right, b_left), 22.0, BalloonTailKind::Link { other_body: b2, other_attach: 0.75, other_width: 16.0 }).unwrap();
        let (lg, lr) = linked.evaluate().unwrap();
        assert!(body_contains(&lg, lr, [0.5 * (a_right[0] + b_left[0]), 0.5 * (a_right[1] + b_left[1])]), "{name}+link");
        if name != "drawn" { assert_eq!(lg.subpaths().len(), 1, "{name}+link fuses into one contour; areas={:?}", lg.subpaths().iter().map(|s| eval_area(&PathGeometry::new(vec![s.clone()]).unwrap(), FillRule::NonZero)).collect::<Vec<_>>()); }
    }
}

#[test]
fn growth_scales_about_pin_without_feedback_and_syncs_r10_atomically() {
    let r = BalloonRecipe::single(BalloonBodyKind::Ellipse, [20.0, 20.0, 120.0, 80.0], 0.0, Some([20.0, 20.0])).unwrap();
    let (r, tk) = r.add_tail(1, 0.5, open_line([80.0, 100.0], [80.0, 160.0]), 20.0, BalloonTailKind::Pointed).unwrap();
    let (story, frame, res1) = (make_story("Hello!"), area_frame(1, Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 2.0 })), make_result("Hello!", 1.0));
    let (vo, pid, tid) = VectorObject::default().with_balloon_and_text(r.clone(), balloon_style(), &story, &frame, &res1, &[], Affine64::default()).unwrap();
    let orig_geo = vo.find(pid).and_then(|p| vo.record(p)).and_then(Record::path).unwrap().geometry.clone();

    let long = make_story("Hello from a much longer comic line!");
    let grown_vo = vo.grow_balloon_for_text(tid, &long, &frame, &make_result(&long.text, 1.4), &[], Affine64::default(), &[]).unwrap();
    let gp = grown_vo.find(pid).and_then(|p| grown_vo.record(p)).and_then(Record::path).unwrap();
    let gb = gp.balloon.as_ref().unwrap().body(1).unwrap();
    assert_eq!((gb.scale, gb.frame), (1.4, [20.0, 20.0, 120.0, 80.0]));
    let [gx0, gy0, gx1, _] = gb.outline().unwrap().0.hull();
    assert!((gx0 - 20.0).abs() < 0.05 && (gy0 - 20.0).abs() < 0.05 && (gx1 - 188.0).abs() < 0.05);
    let tip = gp.balloon.as_ref().unwrap().resolve_tail_centerline(gp.balloon.as_ref().unwrap().tail(tk).unwrap()).unwrap().subpaths()[0].anchor(1).point();
    assert!((tip[1] - 160.0).abs() < 0.05);

    let back = grown_vo.grow_balloon_for_text(tid, &story, &frame, &res1, &[], Affine64::default(), &[]).unwrap();
    assert_eq!(back.find(pid).and_then(|p| back.record(p)).and_then(Record::path).unwrap().geometry, orig_geo);
    assert!(vo.edit_balloon(pid, r.with_body_scales(&[(1, 1.25)]).unwrap(), &[]).is_err());
}

#[test]
fn recipe_edits_keep_keys_monotonic_links_stable_and_settled_protected() {
    let r = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 120.0, 80.0], 0.0, None).unwrap();
    let (r, t1) = r.add_tail(1, 0.5, open_line([60.0, 80.0], [60.0, 130.0]), 18.0, BalloonTailKind::Pointed).unwrap();
    let (vo, pid, tid) = VectorObject::default()
        .with_balloon_and_text(r.clone(), balloon_style(), &make_story("Hey!"), &area_frame(1, None), &make_result("Hey!", 1.0), &[], Affine64::default())
        .unwrap();

    let moved = r.edit_tail(t1, |t| { t.attach = 0.4; t.centerline = open_line([60.0, 80.0], [110.0, 150.0]); }).unwrap();
    let vo_tail = vo.edit_balloon(pid, moved.clone(), &[]).unwrap();
    assert!(!vo_tail.text_item(tid).unwrap().state().is_settled());

    let (readded, t2) = moved.remove_tail(t1).unwrap().add_tail(1, 0.6, open_line([60.0, 80.0], [20.0, 140.0]), 16.0, BalloonTailKind::Round).unwrap();
    assert_eq!((t2, readded.next_key), (3, 4));
    let vo_t2 = vo_tail.edit_balloon(pid, readded.clone(), &[]).unwrap();

    let resized = readded.edit_body(1, |b| b.frame[2] = 160.0).unwrap();
    assert!(vo_t2.edit_balloon(pid, resized.clone(), &[]).is_err());
    let vo_ok = vo_t2.edit_balloon(pid, resized, &[TextUpdate { id: tid, story: None, frame: None, result: Arc::new(make_result("Hey!", 1.0)), media: None, placement: None }]).unwrap();
    assert!(!vo_ok.text_item(tid).unwrap().state().is_settled());

    let (two, b2) = readded.add_body(BalloonBodyKind::Cloud { reps: 8, depth: 0.2, phase: 0.0 }, [200.0, 0.0, 100.0, 80.0], 0.0, None, 1.0).unwrap();
    let vo_two = vo_t2.edit_balloon(pid, two, &[]).unwrap();
    let mut recs: Vec<Record> = vo_two.records().map(|(_, r)| r.clone()).collect();
    for r in &mut recs { if let Record::Text(t) = r { t.frame_bytes = Arc::from([0xff, 0x00]); } }
    let settled = VectorObject::with_slots(VectorObject::from_records(recs).chunks().to_vec(), vo_two.slots().clone()).resolve_texts().unwrap();
    assert!(settled.text_item(tid).unwrap().state().is_settled());
    assert!(settled.remove_balloon_body(pid, b2, false, &[]).is_err());
}

#[test]
fn join_separate_remove_body_and_copy_one_body_keep_keys_and_links_exact() {
    let (r_a, tail_a) = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 140.0, 90.0], 0.0, None).unwrap()
        .add_tail(1, 0.75, open_line([0.0, 45.0], [-40.0, 80.0]), 16.0, BalloonTailKind::Pointed).unwrap();
    let (r_b, _) = BalloonRecipe::single(BalloonBodyKind::RoundedRect([14.0; 4]), [110.0, 50.0, 130.0, 80.0], 0.0, None).unwrap()
        .add_tail(1, 0.5, open_line([175.0, 130.0], [200.0, 180.0]), 18.0, BalloonTailKind::Pointed).unwrap();
    let (vo, pa, ta) = VectorObject::default().with_balloon_and_text(r_a, balloon_style(), &make_story("First!"), &area_frame(1, None), &make_result("First!", 1.0), &[], Affine64::default()).unwrap();
    let (vo, pb, tb) = vo.with_balloon_and_text(r_b, balloon_style(), &make_story("Second!"), &area_frame(1, None), &make_result("Second!", 1.0), &[], Affine64::default()).unwrap();

    let (joined, key_map, link_key) = vo.join_balloons(pa, pb, Some(BalloonLinkSpec {
        from_body: 1, to_source_body: 1, from_attach: None, to_attach: None, from_width: 16.0, to_width: 14.0, bend: None,
    }), &[]).unwrap();
    let b_key = key_map[&1];
    assert!(!joined.contains(pb) && b_key != 1 && link_key.is_some());
    let jrec = joined.find(pa).and_then(|p| joined.record(p)).and_then(Record::path).unwrap().balloon.as_ref().unwrap();
    assert_eq!((jrec.bodies.len(), jrec.tails.len()), (2, 3));
    assert!(jrec.tail(tail_a).is_some());
    assert_eq!(joined.text_item(tb).unwrap().links.as_ref(), &[pa]);

    let (cp_id, cp_tids, other) = joined.copy_balloon_bodies_into(pa, &BTreeSet::from([b_key]), &BTreeSet::from([tb]), &VectorObject::default(), Some(translate(50.0, 20.0))).unwrap();
    let cp_rec = other.find(cp_id).and_then(|p| other.record(p)).and_then(Record::path).unwrap().balloon.as_ref().unwrap();
    assert_eq!((cp_rec.bodies.len(), cp_rec.tails.len()), (1, 1));
    assert_eq!(other.text_item(*cp_tids.iter().next().unwrap()).unwrap().links.as_ref(), &[cp_id]);

    let (sep, new_pb, gone_links) = joined.separate_balloon_bodies(pa, &BTreeSet::from([b_key]), &[]).unwrap();
    assert_eq!(gone_links, vec![link_key.unwrap()]);
    assert_eq!(sep.text_item(ta).unwrap().links.as_ref(), &[pa]);
    assert_eq!(sep.text_item(tb).unwrap().links.as_ref(), &[new_pb]);
    assert_eq!(sep.find(pa).and_then(|p| sep.record(p)).and_then(Record::path).unwrap().balloon.as_ref().unwrap().next_key, jrec.next_key);

    let (after_rem, gone_tails) = joined.remove_balloon_body(pa, b_key, false, &[]).unwrap();
    assert_eq!(gone_tails.len(), 2);
    let tb_det = after_rem.text_item(tb).unwrap();
    assert!(tb_det.links.is_empty());
    let TextState::Editable { frame, story, .. } = tb_det.state() else { panic!("editable") };
    assert_eq!(story.text.as_ref(), "Second!");
    assert!(matches!(frame.regions.as_ref().unwrap()[0].operands[0], Operand::Owned { .. }));
}

#[test]
fn panel_cut_and_legacy_1_1_3_compatibility_roundtrip() {
    let (recipe, _) = BalloonRecipe::single(BalloonBodyKind::Cloud { reps: 10, depth: 0.2, phase: 0.0 }, [0.0, 20.0, 160.0, 100.0], 0.0, None).unwrap()
        .add_tail(1, 0.5, open_line([80.0, 120.0], [110.0, 175.0]), 22.0, BalloonTailKind::Pointed).unwrap();
    let (vo, pid) = VectorObject::default().with_balloon(recipe.clone(), balloon_style(), None).unwrap();
    assert!(!vo.has_tree_or_text() && !vo.needs_fallback());

    let encoded = encode_chunk(&vo.chunks()[0]);
    let mut reading = Reading::slots(0);
    let decoded = decode_chunk(&encoded, 1, &mut reading).unwrap();
    assert!(!reading.uses_new_vocab);
    let dp = decoded.records()[0].path().unwrap();
    assert_eq!(dp.balloon.as_deref(), Some(&recipe));
    let mut stripped = dp.clone();
    (stripped.balloon, stripped.unknown) = (None, None);
    let legacy = decode_chunk(&encode_chunk(&VectorChunk::new(vec![Record::Path(stripped)])), 1, &mut Reading::slots(0)).unwrap();
    assert_eq!(legacy.records()[0].path().unwrap().geometry, dp.geometry);

    let cut_vo = vo.set_balloon_clip(pid, Some(rect_clip([40.0, 0.0, 200.0, 220.0]).unwrap()), &[]).unwrap();
    let cut_p = cut_vo.find(pid).and_then(|p| cut_vo.record(p)).and_then(Record::path).unwrap();
    assert_eq!(cut_p.balloon.as_deref(), Some(&recipe));
    assert!(cut_p.hit([100.0, 70.0], 1.0) && !cut_p.hit([20.0, 70.0], 1.0));

    let mut ed = Editor::new(Document::new(PortableId::random(), 320, 240, DocumentNames { paint: "p".into(), paper: "bg".into() }));
    let (_, edit) = ed.document().create_vector_layer_edit("Balloons", cut_vo, None, 0).unwrap();
    ed.perform(edit).unwrap();
    let cancel = AtomicBool::new(false);
    let cap = ed.capture(1, Default::default()).unwrap();
    let mut bytes = Vec::new();
    PreparedPackage::prepare(&cap, None, &cancel).unwrap().write(&mut bytes, &cancel).unwrap();
    let OpenOutcome::Candidate { artwork, .. } = open(ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap(), Default::default(), &cancel).unwrap() else { panic!("reopen") };
    let reopened = Document::from_artwork(artwork).unwrap();
    let layer = reopened.scene().order().iter().copied().find(|&h| reopened.scene().vector_layer(h).is_some()).unwrap();
    let rp = reopened.scene().vector_layer(layer).unwrap();
    let rp_item = rp.find(pid).and_then(|p| rp.record(p)).and_then(Record::path).unwrap();
    assert_eq!(rp_item.balloon.as_deref(), Some(&recipe));
    assert!(rp_item.clip.is_some());
}

#[test]
fn join_across_groups_and_four_body_six_tail_speed() {
    let r_a = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 100.0, 60.0], 0.0, None).unwrap();
    let r_b = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 100.0, 60.0], 0.0, None).unwrap();
    let mut tb = TextItem::new(ItemId(3), 0, 1, area_frame(1, None).canonical_encode().unwrap().into());
    tb.links = Box::from([ItemId(2)]);
    let mut grp = GroupItem::new(ItemId(4));
    grp.placement = translate(90.0, 40.0);
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Path(PathItem::new_balloon(ItemId(1), r_a, balloon_style()).unwrap()),
            Record::Group(grp),
            Record::Path(PathItem::new_balloon(ItemId(2), r_b, balloon_style()).unwrap()),
            Record::Text(Box::new(tb)),
            Record::End,
        ]).chunks().to_vec(),
        Arc::from([
            Slot::TextStory(Resource::from(make_story("In group").canonical_encode().unwrap())),
            Slot::TextResult(Resource::from(encode_result(&make_result("In group", 1.0)))),
        ]),
    ).resolve_texts().unwrap();
    let (joined, km, _) = vo.join_balloons(ItemId(1), ItemId(2), None, &[]).unwrap();
    assert_eq!(joined.find(ItemId(1)).and_then(|p| joined.record(p)).and_then(Record::path).unwrap().balloon.as_ref().unwrap().body(km[&1]).unwrap().frame, [90.0, 40.0, 100.0, 60.0]);
    assert!(!joined.text_item(ItemId(3)).unwrap().state().is_settled());

    let r = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 180.0, 100.0], 0.0, None).unwrap();
    let (r, b2) = r.add_body(BalloonBodyKind::Cloud { reps: 10, depth: 0.2, phase: 0.0 }, [160.0, 60.0, 170.0, 100.0], 0.1, None, 1.0).unwrap();
    let (r, b3) = r.add_body(BalloonBodyKind::Burst { reps: 12, depth: 0.25, phase: 0.0 }, [310.0, 10.0, 160.0, 110.0], -0.1, None, 1.0).unwrap();
    let (r, b4) = r.add_body(BalloonBodyKind::Wavy { reps: 8, depth: 0.15, phase: 0.2 }, [120.0, 180.0, 190.0, 95.0], 0.0, None, 1.0).unwrap();
    let (r, _) = r.add_tail(1, 0.55, open_line([90.0, 100.0], [50.0, 170.0]), 22.0, BalloonTailKind::Pointed).unwrap();
    let (r, _) = r.add_tail(b2, 0.45, curved_line([245.0, 160.0], [285.0, 195.0], [270.0, 235.0]), 20.0, BalloonTailKind::Pointed).unwrap();
    let (r, _) = r.add_tail(b3, 0.3, curved_line([470.0, 65.0], [510.0, 95.0], [530.0, 145.0]), 16.0, BalloonTailKind::Round).unwrap();
    let (r, _) = r.add_tail(b4, 0.5, open_line([215.0, 275.0], [215.0, 390.0]), 24.0, BalloonTailKind::Bubbles { count: 4, last_fraction: 0.35 }).unwrap();
    let (r, _) = r.add_tail(1, 0.25, open_line([180.0, 50.0], [160.0, 110.0]), 18.0, BalloonTailKind::Link { other_body: b2, other_attach: 0.85, other_width: 16.0 }).unwrap();
    let (r, _) = r.add_tail(b2, 0.25, curved_line([330.0, 110.0], [320.0, 75.0], [310.0, 65.0]), 16.0, BalloonTailKind::Link { other_body: b3, other_attach: 0.75, other_width: 14.0 }).unwrap();
    let (geo, rule) = r.evaluate().unwrap();
    assert!(eval_area(&geo, rule) > 30_000.0);
    let start = std::time::Instant::now();
    for _ in 0..20 { let _ = r.evaluate().unwrap(); }
    let avg_ms = start.elapsed().as_secs_f64() * 1000.0 / 20.0;
    eprintln!("4 bodies + 6 tails evaluate avg: {avg_ms:.3} ms (anchors={})", geo.anchor_count());
    if !cfg!(debug_assertions) { assert!(avg_ms < 1.0, "took {avg_ms:.3} ms"); }
}

#[test]
fn sourceless_union_runs_fall_back_to_straight_chords_cleanly() {
    let base = BalloonRecipe::single(BalloonBodyKind::RoundedRect([12.0; 4]), [0.0, 0.0, 120.0, 80.0], 0.0, None).unwrap();
    let (coincident, _) = base.add_body(BalloonBodyKind::RoundedRect([12.0; 4]), [60.0, 0.0, 120.0, 80.0], 0.0, None, 1.0).unwrap();
    let (cg, cr) = coincident.evaluate().unwrap();
    assert_eq!(cg.subpaths().len(), 1);
    let (ref_g, ref_r) = BalloonRecipe::single(BalloonBodyKind::RoundedRect([12.0; 4]), [0.0, 0.0, 180.0, 80.0], 0.0, None).unwrap().evaluate().unwrap();
    assert!((eval_area(&cg, cr) - eval_area(&ref_g, ref_r)).abs() < 0.5);
    assert!(cg.anchor_count() <= 16);

    let (curved, _) = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 140.0, 90.0], 0.0, None).unwrap()
        .add_tail(1, 0.5, curved_line([70.0, 90.0], [115.0, 125.0], [80.0, 175.0]), 22.0, BalloonTailKind::Pointed).unwrap();
    let (tg, tr) = curved.evaluate().unwrap();
    assert_eq!(tg.subpaths().len(), 1);
    assert!(body_contains(&tg, tr, [94.0, 128.0]) && tg.subpaths()[0].segments().any(|s| s.is_line()));

    for [w, h] in [[300.0, 100.0], [100.0, 300.0]] {
        let cloud = BalloonBody { key: 1, frame: [0.0, 0.0, w, h], rotation: 0.0, pin: [w * 0.5, h * 0.5], scale: 1.0, kind: BalloonBodyKind::Cloud { reps: 14, depth: 0.22, phase: 0.0 } };
        let (cg, cr) = cloud.outline().unwrap();
        let feet: Vec<[f64; 2]> = (0..cg.subpaths()[0].len()).map(|i| cg.subpaths()[0].anchor(i).point()).collect();
        let chords: Vec<f64> = (0..feet.len()).map(|i| dist2d(feet[i], feet[(i + 1) % feet.len()])).collect();
        let (min_c, max_c) = chords.iter().copied().fold((f64::INFINITY, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert!(max_c / min_c < 1.6 && eval_area(&cg, cr) > w * h * 0.6, "cloud {w}x{h} chords {min_c:.1}..{max_c:.1}");

        let burst = BalloonBody { key: 1, frame: [0.0, 0.0, w, h], rotation: 0.0, pin: [w * 0.5, h * 0.5], scale: 1.0, kind: BalloonBodyKind::Burst { reps: 14, depth: 0.28, phase: 0.0 } };
        let (bg, br) = burst.outline().unwrap();
        let valleys: Vec<[f64; 2]> = (0..bg.subpaths()[0].len()).skip(1).step_by(2).map(|i| bg.subpaths()[0].anchor(i).point()).collect();
        let v_chords: Vec<f64> = (0..valleys.len()).map(|i| dist2d(valleys[i], valleys[(i + 1) % valleys.len()])).collect();
        let (vmin, vmax) = v_chords.iter().copied().fold((f64::INFINITY, 0.0f64), |(lo, hi), v| (lo.min(v), hi.max(v)));
        assert!(vmax / vmin < 1.6 && eval_area(&bg, br) > w * h * 0.45, "burst {w}x{h} valleys {vmin:.1}..{vmax:.1}");
    }

    let cloud_b = BalloonRecipe::single(BalloonBodyKind::Cloud { reps: 10, depth: 0.22, phase: 0.0 }, [0.0, 0.0, 150.0, 90.0], 0.0, None).unwrap();
    let (cbg, cbr) = cloud_b.evaluate().unwrap();
    let body_rings = eval_rings(&cbg, cbr);
    let a_bot = cloud_b.body(1).unwrap().attachment(0.5).unwrap().point;
    let (thought, _) = cloud_b.add_tail(1, 0.5, curved_line(a_bot, [a_bot[0] + 25.0, a_bot[1] + 32.0], [a_bot[0] + 5.0, a_bot[1] + 72.0]), 20.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap();
    let (tg, _) = thought.evaluate().unwrap();
    assert_eq!(tg.subpaths().len(), 4, "cloud + 3 separate thought bubbles");
    for sp in &tg.subpaths()[1..] {
        let [x0, y0, x1, y1] = PathGeometry::new(vec![sp.clone()]).unwrap().hull();
        let (center, rad) = ([0.5 * (x0 + x1), 0.5 * (y0 + y1)], 0.5 * (x1 - x0));
        let gap = min_dist_to_rings(center, &body_rings) - rad;
        assert!(gap >= rad * 0.9, "bubble gap {gap:.2} must be at least ~radius {rad:.2}");
    }
}

#[test]
fn bubble_tail_centers_move_continuously_when_shortening_tail_or_growing_body() {
    let bubble_centers = |recipe: &BalloonRecipe| -> [[f64; 2]; 3] {
        let body = recipe.body(1).unwrap();
        let (bg, br) = body.outline().unwrap();
        let mut segs = Vec::new();
        let body_rings = flatten_tagged(&bg, br, true, &mut segs);
        let tail = &recipe.tails[0];
        let BalloonTailKind::Bubbles { count, last_fraction } = tail.kind else { panic!("bubbles") };
        let resolved = recipe.resolve_tail_centerline(tail).unwrap();
        let arc = SubpathArc::from_subpath(&resolved.subpaths()[0]).unwrap();
        let f_start = first_bubble_fraction(&arc, count, tail.base_width, last_fraction, &body_rings);
        std::array::from_fn(|idx| {
            let frac = f_start + (1.0 - f_start) * (idx as f64 / (count - 1) as f64);
            arc.sample_fraction(frac).0
        })
    };

    let base = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 180.0, 100.0], 0.0, None).unwrap();
    let a_bot = base.body(1).unwrap().attachment(0.5).unwrap().point;
    let step = 0.25;
    let mut prev: Option<[[f64; 2]; 3]> = None;
    let mut len = 80.0;
    while len >= 4.0 {
        let (recipe, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + len]), 24.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.35 }).unwrap();
        let centers = bubble_centers(&recipe);
        assert!(recipe.evaluate().is_ok());
        if let Some(p) = prev {
            for i in 0..3 {
                let d = dist2d(p[i], centers[i]);
                assert!(d <= 3.0 * step, "tail shorten L={len:.2} bubble {i} jumped by {d:.4} px");
            }
        }
        prev = Some(centers);
        len -= step;
    }

    let (short_hi, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 24.0]), 24.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.35 }).unwrap();
    let (short_lo, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 24.0 - 1.0 / 256.0]), 24.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.35 }).unwrap();
    let (c_hi, c_lo) = (bubble_centers(&short_hi), bubble_centers(&short_lo));
    for i in 0..3 {
        let d = dist2d(c_hi[i], c_lo[i]);
        assert!(d < 0.05, "1/256 px shortening across 24 px jumped bubble {i} by {d:.4} px");
    }

    let (base_tail, _) = base.add_tail(1, 0.5, open_line(a_bot, [a_bot[0], a_bot[1] + 85.0]), 24.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.35 }).unwrap();
    let scale_step = 0.01;
    let edge_step = 50.0 * scale_step;
    let mut prev_grow: Option<[[f64; 2]; 3]> = None;
    for k in 0..=150 {
        let scale = 1.0 + k as f64 * scale_step;
        let grown = base_tail.with_body_scales(&[(1, scale)]).unwrap();
        let centers = bubble_centers(&grown);
        assert!(grown.evaluate().is_ok());
        if let Some(p) = prev_grow {
            for i in 0..3 {
                let d = dist2d(p[i], centers[i]);
                assert!(d <= 3.0 * edge_step, "body grow scale={scale:.2} bubble {i} jumped by {d:.4} px (edge step {edge_step:.2})");
            }
        }
        prev_grow = Some(centers);
    }
}

#[test]
fn joining_front_balloon_onto_back_balloon_lifts_rebound_text_above_joined_path() {
    let r_back = BalloonRecipe::single(BalloonBodyKind::Ellipse, [0.0, 0.0, 120.0, 80.0], 0.0, None).unwrap();
    let r_front = BalloonRecipe::single(BalloonBodyKind::Ellipse, [200.0, 0.0, 120.0, 80.0], 0.0, None).unwrap();
    let (vo, p_back, t_back) = VectorObject::default()
        .with_balloon_and_text(r_back, balloon_style(), &make_story("Back"), &area_frame(1, None), &make_result("Back", 1.0), &[], Affine64::default())
        .unwrap();
    let (vo, p_front, t_front) = vo
        .with_balloon_and_text(r_front, balloon_style(), &make_story("Front"), &area_frame(1, None), &make_result("Front", 1.0), &[], Affine64::default())
        .unwrap();
    let link = BalloonLinkSpec { from_body: 1, to_source_body: 1, from_attach: None, to_attach: None, from_width: 20.0, to_width: 20.0, bend: None };
    let (joined, _, _) = vo.join_balloons(p_front, p_back, Some(link), &[]).unwrap();
    let order: Vec<ItemId> = joined.records().filter_map(|(_, r)| r.id()).collect();
    let pos_path = order.iter().position(|&id| id == p_front).unwrap();
    let pos_t_front = order.iter().position(|&id| id == t_front).unwrap();
    let pos_t_back = order.iter().position(|&id| id == t_back).unwrap();
    assert!(pos_t_front < pos_path && pos_t_back < pos_path, "both linked texts must paint above joined balloon: {order:?}");
}

#[test]
fn words_linked_to_balloon_in_turned_and_scaled_group_resolve_as_outside() {
    let base = BalloonRecipe::single(BalloonBodyKind::Cloud { reps: 10, depth: 0.9, phase: 0.0 }, [20.0, 30.0, 180.0, 110.0], 0.0, None).unwrap();
    let (recipe, _) = base.add_tail(1, 0.5, open_line([110.0, 140.0], [140.0, 210.0]), 22.0, BalloonTailKind::Bubbles { count: 3, last_fraction: 0.4 }).unwrap();
    let frame = area_frame(1, Some(FrameFit { mode: FitMode::Grow, min_ratio: 1.0, max_ratio: 8.0 }));
    let story = make_story("Words inside a turned group");
    let result = make_result("Words inside a turned group", 1.0);
    let (outside, bid, tid) = VectorObject::default()
        .with_balloon_and_text(recipe, balloon_style(), &story, &frame, &result, &[], Affine64::default())
        .unwrap();

    let (grouped, gid) = outside.group_items(&BTreeSet::from([bid, tid])).unwrap();
    let (sin, cos) = 0.45_f64.sin_cos();
    let s = 1.75;
    let turned_scaled = Affine64([s * cos, s * sin, -s * sin, s * cos, 140.0, 90.0]);
    let inside = grouped.place_item(gid, turned_scaled).unwrap();
    assert!(!inside.text_item(tid).unwrap().state().is_settled());

    let t_out = outside.text_item(tid).unwrap();
    let t_in = inside.text_item(tid).unwrap();
    let ctx_out = outside.resolve_area_context(tid, &frame, t_out.placement, &t_out.links).unwrap();
    let ctx_in = inside.resolve_area_context(tid, &frame, t_in.placement, &t_in.links).unwrap();
    assert_eq!(ctx_in, ctx_out, "linked balloon context in turned and scaled group must match outside");

    let (_, repeat_builds) = crate::authored::vector::count_tree_builds(|| {
        let again = inside.resolve_area_context(tid, &frame, t_in.placement, &t_in.links).unwrap();
        assert_eq!(again, ctx_out);
    });
    assert_eq!(repeat_builds, 0, "resolve_area_context must reuse cached TreeMap");

    let pending_ctx = inside.resolve_area_context(ItemId(999), &frame, turned_scaled, &[bid]).unwrap();
    let sh_out = &ctx_out.linked[&(0, 1)];
    let sh_pend = &pending_ctx.linked[&(0, 1)];
    assert_eq!(sh_pend.geometry, sh_out.geometry);
    assert_eq!(sh_pend.rule, sh_out.rule);
    assert_eq!(sh_pend.body, sh_out.body);
    for (a, b) in sh_pend.transform.0.iter().zip(sh_out.transform.0.iter()) {
        assert!((a - b).abs() < 1e-12, "pending link transform drifted: {:?} vs {:?}", sh_pend.transform, sh_out.transform);
    }

    let (ungrouped, _) = inside.ungroup_item(gid).unwrap();
    let t_un = ungrouped.text_item(tid).unwrap();
    assert!(!t_un.state().is_settled(), "ungroup keeps linked text editable");
    assert_eq!(t_un.links.as_ref(), &[bid], "ungroup keeps balloon link");
    let ctx_un = ungrouped.resolve_area_context(tid, &frame, t_un.placement, &t_un.links).unwrap();
    let sh_un = &ctx_un.linked[&(0, 1)];
    let inv = turned_scaled.inverse().unwrap();
    for (a, b) in sh_un.transform.0.iter().zip(inv.0.iter()) {
        assert!((a - b).abs() < 1e-12, "ungrouped link transform must invert group placement: {:?} vs {:?}", sh_un.transform, inv);
    }
    let un_in_text = sh_un.geometry.transformed(|p| sh_un.transform.map(p)).unwrap();
    for (a, b) in un_in_text.hull().iter().zip(sh_out.geometry.hull().iter()) {
        assert!((a - b).abs() < 1e-6, "ungrouped text-space hull drifted: {:?} vs {:?}", un_in_text.hull(), sh_out.geometry.hull());
    }
}
