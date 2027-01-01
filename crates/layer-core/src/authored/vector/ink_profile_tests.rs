use super::*;
use crate::authored::text::{
    Gradient, GradientBox, GradientKind, GradientMix, GradientSpread, GroupItem,
    StepEntry, StepList, StepOp, TextItem,
};
use crate::color::{RgbColor, RgbSpace};
use crate::package::vector_records::{MAX_PROPERTY_BYTES, ValueClass, kind_word, tag_word};

fn stop(segment: u32, t: f32, rgba: [f32; 4], flow: f32) -> InkStop {
    InkStop { segment, t, rgba, flow }
}

fn unknown_pair(base: u64) -> (UnknownProperty, UnknownProperty, Unknown) {
    let keep = UnknownProperty { tag: tag_word(base, IGNORABLE | COPY_SAFE, ValueClass::Data), value: Arc::from([1u8, 2]) };
    let drop_me = UnknownProperty { tag: tag_word(base + 1, IGNORABLE, ValueClass::Data), value: Arc::from([3u8]) };
    let both = Some(Arc::from([keep.clone(), drop_me.clone()]));
    (keep, drop_me, both)
}

fn line_geometry(anchors: &[[f64; 2]], closed: bool) -> Arc<PathGeometry> {
    let anchors: Vec<_> = anchors.iter().copied().map(Anchor::corner).collect();
    Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, closed)]).unwrap())
}

fn fallback_pic() -> crate::authored::Image {
    crate::authored::Image::new(crate::color::source::rgba8_source([16, 16], |x, y| [x as u8, y as u8, 128, 255]))
}

#[test]
fn ink_profile_validation_rejects_bad_order_count_ranges_and_nonfinite_and_allows_extended_rgb() {
    assert!(InkProfile::new(vec![]).is_err());
    assert!(InkProfile::new(vec![stop(0, 0.5, [1., 0., 0., 1.], 1.), stop(0, 0.5, [0., 1., 0., 1.], 1.)]).is_err());
    assert!(InkProfile::new(vec![stop(0, -0.0, [1., 0., 0., 1.], 1.), stop(0, 0.0, [0., 1., 0., 1.], 1.)]).is_err());
    assert!(InkProfile::new(vec![stop(0, 0.6, [1., 0., 0., 1.], 1.), stop(0, 0.5, [0., 1., 0., 1.], 1.)]).is_err());
    assert!(InkProfile::new(vec![stop(1, 0.0, [1., 0., 0., 1.], 1.), stop(0, 1.0, [0., 1., 0., 1.], 1.)]).is_err());
    for bad in [-0.01, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(InkProfile::new(vec![stop(0, bad, [0., 0., 0., 1.], 1.)]).is_err());
        assert!(InkProfile::new(vec![stop(0, 0.5, [0., 0., 0., bad], 1.)]).is_err());
        assert!(InkProfile::new(vec![stop(0, 0.5, [0., 0., 0., 1.], bad)]).is_err());
    }
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(InkProfile::new(vec![stop(0, 0.5, [bad, 0., 0., 1.], 1.)]).is_err());
        assert!(InkProfile::new(vec![stop(0, 0.5, [0., bad, 0., 1.], 1.)]).is_err());
        assert!(InkProfile::new(vec![stop(0, 0.5, [0., 0., bad, 1.], 1.)]).is_err());
    }
    let extended = InkProfile::new(vec![
        stop(0, 0.0, [-0.1, 1.2, 0.5, 0.8], 0.6),
        stop(0, 1.0, [f32::MAX, -f32::MAX, 0.0, 1.0], 1.0),
        stop(1, 0.0, [0.2, 0.3, 0.4, 0.0], 0.0),
    ]).unwrap();
    assert_eq!(extended.stops().len(), 3);
    assert_eq!(extended.stops()[0].rgba, [-0.1, 1.2, 0.5, 0.8]);

    let limit = MAX_PROPERTY_BYTES / 25;
    let too_many: Vec<_> = (0..=limit).map(|i| stop(i as u32, 0.0, [0., 0., 0., 1.], 1.)).collect();
    assert!(InkProfile::new(too_many).is_err());
}

#[test]
fn ink_profile_interpolation_handles_mix_peak_ends_joins_high_segments_and_extremes() {
    let red_blue = InkProfile::new(vec![
        stop(0, 0.0, [1.0, 0.0, 0.0, 1.0], 1.0),
        stop(0, 1.0, [0.0, 0.0, 1.0, 0.5], 0.0),
    ]).unwrap();
    let mid = red_blue.at(0, 0.5);
    assert_eq!((mid.segment, mid.t, mid.rgba, mid.flow), (0, 0.5, [0.5, 0.0, 0.5, 0.75], 0.5));

    let cross = InkProfile::new(vec![
        stop(0, 0.0, [0.2, 0.4, 0.6, 1.0], 0.0),
        stop(0, 1.0, [0.2, 0.4, 0.6, 0.0], 1.0),
    ]).unwrap();
    assert_eq!(cross.at(0, 0.0).rgba[3] * cross.at(0, 0.0).flow, 0.0);
    assert_eq!(cross.at(0, 1.0).rgba[3] * cross.at(0, 1.0).flow, 0.0);
    let peak = cross.at(0, 0.5);
    assert_eq!((peak.rgba[3], peak.flow, peak.rgba[3] * peak.flow), (0.5, 0.5, 0.25));

    let held = InkProfile::new(vec![
        stop(1, 0.25, [0.125, 0.25, 0.375, 0.875], 0.625),
        stop(2, 0.75, [0.75, 0.5, 0.25, 0.125], 0.375),
    ]).unwrap();
    assert_eq!(held.at(0, 0.0), stop(0, 0.0, [0.125, 0.25, 0.375, 0.875], 0.625));
    assert_eq!(held.at(1, 0.1), stop(1, 0.1, [0.125, 0.25, 0.375, 0.875], 0.625));
    assert_eq!(held.at(1, 0.25), stop(1, 0.25, [0.125, 0.25, 0.375, 0.875], 0.625));
    assert_eq!(held.at(2, 0.75), stop(2, 0.75, [0.75, 0.5, 0.25, 0.125], 0.375));
    assert_eq!(held.at(2, 0.9), stop(2, 0.9, [0.75, 0.5, 0.25, 0.125], 0.375));
    assert_eq!(held.at(5, 1.0), stop(5, 1.0, [0.75, 0.5, 0.25, 0.125], 0.375));

    let join = InkProfile::new(vec![
        stop(0, 1.0, [1.0, 0.0, 0.0, 1.0], 1.0),
        stop(1, 0.0, [0.0, 0.0, 1.0, 0.25], 0.5),
    ]).unwrap();
    assert_eq!(join.segment_stops(0), &[stop(0, 1.0, [1.0, 0.0, 0.0, 1.0], 1.0)]);
    assert_eq!(join.segment_stops(1), &[stop(1, 0.0, [0.0, 0.0, 1.0, 0.25], 0.5)]);
    assert_eq!(join.segment_stops(2), &[]);
    assert_eq!(join.at(0, 1.0), stop(0, 1.0, [1.0, 0.0, 0.0, 1.0], 1.0));
    assert_eq!(join.at(1, 0.0), stop(1, 0.0, [0.0, 0.0, 1.0, 0.25], 0.5));
    let between_coincident = join.at(0, 1.0 + 1e-12);
    assert!(between_coincident.rgba.iter().all(|v| v.is_finite()) && between_coincident.flow.is_finite());

    let near_join = InkProfile::new(vec![
        stop(0, 1.0, [1.0, 0.0, 0.0, 1.0], 0.0),
        stop(1, 2.0f32.powi(-60), [0.0, 0.0, 1.0, 1.0], 1.0),
    ]).unwrap();
    let mid_join = near_join.at(1, 2.0f64.powi(-61));
    assert_eq!(mid_join.flow, 0.5);
    assert_eq!(mid_join.rgba, [0.5, 0.0, 0.5, 1.0]);
    assert_eq!(near_join.at(0, 1.0).flow, 0.0);
    assert_eq!(near_join.at(1, 2.0f64.powi(-60)).flow, 1.0);

    let high = u32::MAX - 1;
    let t0 = 0.5f32;
    let t1 = f32::from_bits(t0.to_bits() + 1);
    let t_mid = (f64::from(t0) + f64::from(t1)) * 0.5;
    let fine = InkProfile::new(vec![
        stop(high, t0, [1.0, 0.0, 0.0, 1.0], 1.0),
        stop(high, t1, [0.0, 0.0, 1.0, 0.5], 0.0),
    ]).unwrap();
    let sample = fine.at(high, t_mid);
    assert_eq!(sample.segment, high);
    assert_eq!(sample.t, t_mid as f32);
    assert_eq!((sample.rgba, sample.flow), ([0.5, 0.0, 0.5, 0.75], 0.5));

    let extreme = InkProfile::new(vec![
        stop(0, 0.0, [f32::MAX, -f32::MAX, -0.1, 1.0], 1.0),
        stop(0, 1.0, [-f32::MAX, f32::MAX, 1.2, 0.0], 0.0),
    ]).unwrap();
    let emid = extreme.at(0, 0.5);
    assert!(emid.rgba.iter().all(|v| v.is_finite()) && emid.flow.is_finite());
    assert_eq!(emid.rgba[0], 0.0);
    assert_eq!(emid.rgba[1], 0.0);
    assert!((emid.rgba[2] - 0.55).abs() < 1e-6);
    assert_eq!((emid.rgba[3], emid.flow), (0.5, 0.5));
}

#[test]
fn stroke_and_path_validation_enforce_color_and_global_segment_addresses() {
    let profile = Arc::new(InkProfile::new(vec![
        stop(0, 0.0, [1.0, 0.0, 0.0, 0.0], 1.0),
        stop(0, 1.0, [0.0, 0.0, 1.0, 0.0], 0.5),
    ]).unwrap());
    let gradient = Paint::Gradient {
        gradient: Arc::new(Gradient {
            kind: GradientKind::Linear { start: [0., 0.], end: [10., 0.] },
            box_mode: GradientBox::Absolute,
            spread: GradientSpread::Pad,
            mix: GradientMix::Linear,
            transform: Affine64::default(),
            stops: Box::from([
                (0., RgbColor::BLACK),
                (1., RgbColor::WHITE),
            ]),
        }),
        unknown: None,
    };
    let opaque = Paint::Opaque(OpaqueRecord { kind: kind_word(55), id: 0, properties: Arc::from([]) });
    for paint in [gradient, opaque] {
        let mut s = Stroke::new(paint, 4.);
        s.ink_profile = Some(profile.clone());
        assert!(s.validate().is_err());
    }

    let plain_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 6.);
    let mut clear_stroke = plain_stroke.clone();
    clear_stroke.ink_profile = Some(profile.clone());
    assert!(clear_stroke.validate().is_ok());
    assert_eq!(clear_stroke.reach(), plain_stroke.reach());
    assert_eq!(clear_stroke.width, plain_stroke.width);

    let open_dot = line_geometry(&[[4., 4.]], false);
    assert_eq!(open_dot.segment_count(), 0);
    let dot_path = PathItem::new(ItemId(1), open_dot, Arc::new(Style::new(vec![PaintEntry::Stroke(clear_stroke.clone())])));
    assert!(dot_path.validate().is_err());

    let closed_one = line_geometry(&[[4., 4.]], true);
    assert_eq!(closed_one.segment_count(), 1);
    let closed_one_path = PathItem::new(ItemId(2), closed_one.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(clear_stroke.clone())])));
    assert!(closed_one_path.validate().is_ok());
    let plain_closed = PathItem::new(ItemId(2), closed_one, Arc::new(Style::new(vec![PaintEntry::Stroke(plain_stroke)])));
    assert_eq!(closed_one_path.bounds(), plain_closed.bounds());

    let compound = Arc::new(PathGeometry::new(vec![
        Subpath::new(&[Anchor::corner([0., 0.])], false),
        Subpath::new(&[Anchor::corner([10., 0.]), Anchor::corner([20., 0.])], false),
        Subpath::new(&[Anchor::corner([30., 0.])], true),
        Subpath::new(&[Anchor::corner([40., 0.]), Anchor::corner([50., 0.]), Anchor::corner([45., 10.])], true),
    ]).unwrap());
    assert_eq!(compound.segment_count(), 5);
    let mut ok_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
    ok_stroke.ink_profile = Some(Arc::new(InkProfile::new(vec![
        stop(0, 0.0, [1., 0., 0., 1.], 1.),
        stop(4, 1.0, [0., 0., 1., 1.], 0.5),
    ]).unwrap()));
    assert!(PathItem::new(ItemId(3), compound.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(ok_stroke)]))).validate().is_ok());

    let mut bad_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
    bad_stroke.ink_profile = Some(Arc::new(InkProfile::new(vec![
        stop(0, 0.0, [1., 0., 0., 1.], 1.),
        stop(5, 0.0, [0., 0., 1., 1.], 0.5),
    ]).unwrap()));
    assert!(PathItem::new(ItemId(4), compound, Arc::new(Style::new(vec![PaintEntry::Stroke(bad_stroke)]))).validate().is_err());
}

#[test]
fn set_ink_handles_collapse_zero_segments_preservation_and_rejection() {
    let (c_keep, _, c_both) = unknown_pair(910);
    let (s_keep, _, s_both) = unknown_pair(920);
    let linear_color = RgbColor::from_linear(RgbSpace::DisplayP3, [0.123_456_79, 0.5, 0.25, 0.75]).unwrap();
    assert!(linear_color.linear_rgb.is_some());

    let mut grad_stroke = Stroke::new(Paint::Opaque(OpaqueRecord { kind: kind_word(55), id: 0, properties: Arc::from([]) }), 2.);
    grad_stroke.unknown = s_both.clone();
    assert!(grad_stroke.set_ink(vec![], 1).is_err());
    assert_eq!(grad_stroke.unknown, s_both);

    let mut plain = Stroke::new(Paint::Color { color: linear_color, unknown: c_both.clone() }, 3.);
    plain.unknown = s_both.clone();
    plain.set_ink(vec![], 0).unwrap();
    plain.set_ink(vec![], 2).unwrap();
    assert!(plain.ink_profile.is_none());
    assert_eq!(plain.unknown, s_both);
    assert_eq!(plain.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });

    let matching_lin = linear_color.linear_in(RgbSpace::DisplayP3).unwrap();
    plain.set_ink(vec![stop(0, 0.0, matching_lin, 1.0)], 1).unwrap();
    assert!(plain.ink_profile.is_none());
    assert_eq!(plain.unknown, s_both);
    assert_eq!(plain.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });

    plain.set_ink(vec![stop(0, 0.0, [-0.1, 1.2, 0.5, 0.5], 0.5), stop(0, 1.0, [-0.1, 1.2, 0.5, 0.5], 0.5)], 1).unwrap();
    assert!(plain.ink_profile.is_none());
    let expected_folded = RgbColor::from_linear(RgbSpace::DisplayP3, [-0.1, 1.2, 0.5, 0.25]).unwrap();
    assert_eq!(plain.paint, Paint::Color { color: expected_folded, unknown: Some(Arc::from([c_keep.clone()])) });
    assert_eq!(plain.unknown, Some(Arc::from([s_keep.clone()])));

    let mut decoded_const = Stroke::new(Paint::Color { color: linear_color, unknown: c_both.clone() }, 3.);
    let const_stops = vec![stop(0, 0.0, [0.5, 0.25, 0.125, 0.5], 0.5), stop(0, 1.0, [0.5, 0.25, 0.125, 0.5], 0.5)];
    let const_arc = Arc::new(InkProfile::new(const_stops.clone()).unwrap());
    decoded_const.ink_profile = Some(const_arc.clone());
    decoded_const.unknown = s_both.clone();
    decoded_const.set_ink(const_stops, 1).unwrap();
    assert!(Arc::ptr_eq(decoded_const.ink_profile.as_ref().unwrap(), &const_arc));
    assert_eq!(decoded_const.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });
    assert_eq!(decoded_const.unknown, s_both);

    assert!(decoded_const.set_ink(vec![], 1).is_err());
    assert!(decoded_const.set_ink(vec![stop(1, 0.0, [0.5, 0.25, 0.125, 0.5], 0.5)], 1).is_err());
    assert!(decoded_const.set_ink(vec![stop(0, 0.0, [0.5, 0.25, 0.125, 1.5], 0.5)], 1).is_err());
    assert!(decoded_const.set_ink(vec![stop(0, 0.5, [0.5, 0.25, 0.125, 0.5], 0.5), stop(0, 0.5, [0.5, 0.25, 0.125, 0.5], 0.5)], 1).is_err());
    assert!(decoded_const.set_ink(vec![stop(0, 0.0, [0.5, 0.25, 0.125, 0.5], 0.5)], 0).is_err());
    assert!(Arc::ptr_eq(decoded_const.ink_profile.as_ref().unwrap(), &const_arc));
    assert_eq!(decoded_const.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });
    assert_eq!(decoded_const.unknown, s_both);

    decoded_const.set_ink(vec![], 0).unwrap();
    assert!(decoded_const.ink_profile.is_none());
    assert_eq!(decoded_const.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });
    assert_eq!(decoded_const.unknown, Some(Arc::from([s_keep.clone()])));

    let mut varied = Stroke::new(Paint::Color { color: linear_color, unknown: c_both.clone() }, 3.);
    varied.unknown = s_both.clone();
    varied.set_ink(vec![
        stop(0, 0.0, matching_lin, 0.25),
        stop(0, 1.0, [0.0, 0.0, 1.0, 1.0], 1.0),
    ], 1).unwrap();
    let varied_arc = varied.ink_profile.clone().unwrap();
    assert_eq!(varied.paint, Paint::Color { color: linear_color, unknown: c_both.clone() });
    assert_eq!(varied.unknown, Some(Arc::from([s_keep.clone()])));

    varied.unknown = s_both.clone();
    varied.set_ink(varied_arc.stops().to_vec(), 1).unwrap();
    assert!(Arc::ptr_eq(varied.ink_profile.as_ref().unwrap(), &varied_arc));
    assert_eq!(varied.unknown, s_both);

    varied.set_ink(vec![
        stop(0, 0.0, [1.0, 0.0, 0.0, 0.0], 1.0),
        stop(0, 1.0, [0.0, 0.0, 1.0, 1.0], 1.0),
    ], 1).unwrap();
    let expected_clear = RgbColor::from_linear(RgbSpace::DisplayP3, [1.0, 0.0, 0.0, 0.0]).unwrap();
    assert_eq!(varied.paint, Paint::Color { color: expected_clear, unknown: Some(Arc::from([c_keep.clone()])) });
    assert_eq!(varied.unknown, Some(Arc::from([s_keep.clone()])));
    let retained_profile = varied.ink_profile.as_ref().unwrap();
    assert_eq!(retained_profile.stops().len(), 2);
    assert_eq!(retained_profile.at(0, 1.0).rgba, [0.0, 0.0, 1.0, 1.0]);

    let mut collapse_same_color = Stroke::new(Paint::Color { color: expected_folded, unknown: c_both.clone() }, 3.);
    collapse_same_color.ink_profile = Some(varied_arc);
    collapse_same_color.unknown = s_both.clone();
    collapse_same_color.set_ink(vec![stop(0, 0.0, [-0.1, 1.2, 0.5, 0.5], 0.5)], 1).unwrap();
    assert!(collapse_same_color.ink_profile.is_none());
    assert_eq!(collapse_same_color.paint, Paint::Color { color: expected_folded, unknown: c_both.clone() });
    assert_eq!(collapse_same_color.unknown, Some(Arc::from([s_keep.clone()])));

    let boundary_srgb = RgbColor::new(RgbSpace::Srgb, [0.04045f32, 0.0, 0.0, 1.0]).unwrap();
    assert!(boundary_srgb.linear_rgb.is_none());
    let boundary_lin = boundary_srgb.linear_in(RgbSpace::Srgb).unwrap();
    assert_ne!(RgbColor::from_linear(RgbSpace::Srgb, boundary_lin).unwrap(), boundary_srgb);

    let mut unchanged_srgb = Stroke::new(Paint::Color { color: boundary_srgb, unknown: c_both.clone() }, 3.);
    unchanged_srgb.unknown = s_both.clone();
    unchanged_srgb.set_ink(vec![stop(0, 0.0, boundary_lin, 1.0)], 1).unwrap();
    assert!(unchanged_srgb.ink_profile.is_none());
    assert_eq!(unchanged_srgb.paint, Paint::Color { color: boundary_srgb, unknown: c_both.clone() });
    assert_eq!(unchanged_srgb.unknown, s_both);

    unchanged_srgb.set_ink(vec![
        stop(0, 0.0, boundary_lin, 0.25),
        stop(0, 1.0, [0.0, 0.0, 1.0, 1.0], 1.0),
    ], 1).unwrap();
    assert!(unchanged_srgb.ink_profile.is_some());
    assert_eq!(unchanged_srgb.paint, Paint::Color { color: boundary_srgb, unknown: c_both.clone() });
    assert_eq!(unchanged_srgb.unknown, Some(Arc::from([s_keep.clone()])));

    let half_srgb = RgbColor::new(RgbSpace::Srgb, [0.04045f32, 0.0, 0.0, 0.5]).unwrap();
    let mut folded_srgb = Stroke::new(Paint::Color { color: half_srgb, unknown: c_both.clone() }, 3.);
    folded_srgb.ink_profile = unchanged_srgb.ink_profile.clone();
    folded_srgb.unknown = s_both.clone();
    folded_srgb.set_ink(vec![stop(0, 0.0, boundary_lin, 0.5)], 1).unwrap();
    assert!(folded_srgb.ink_profile.is_none());
    assert_eq!(folded_srgb.paint, Paint::Color { color: half_srgb, unknown: c_both });
    assert_eq!(folded_srgb.unknown, Some(Arc::from([s_keep])));
}

#[test]
fn text_and_group_steps_reject_ink_profile_while_keeping_plain_stroke_and_maps() {
    let mut marked_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 2.);
    marked_stroke.ink_profile = Some(Arc::new(InkProfile::new(vec![
        stop(0, 0.0, [1., 0., 0., 1.], 1.),
        stop(0, 1.0, [0., 0., 1., 1.], 0.5),
    ]).unwrap()));
    let marked_steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Stroke(marked_stroke)),
        StepEntry::Contents { unknown: None },
    ])));

    let plain_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 3.5);
    assert_ne!(plain_stroke.width, Stroke::DEFAULT_WIDTH);
    let plain_steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Paint(PaintEntry::Stroke(plain_stroke)),
        StepEntry::Contents { unknown: None },
    ])));

    let bad_map_steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Map { op: Arc::new(StepOp::Perspective { rect: [0., 0., 10., 10.], corners: [[0., 0.]; 4] }), unknown: None },
        StepEntry::Contents { unknown: None },
    ])));

    let base_text = TextItem::new(ItemId(1), 0, 1, Arc::from([]));
    assert!(TextItem { steps: marked_steps.clone(), ..base_text.clone() }.validate().is_err());
    assert!(TextItem { steps: plain_steps.clone(), ..base_text.clone() }.validate().is_ok());
    assert_eq!(TextItem { steps: bad_map_steps.clone(), ..base_text }.validate(), Err("Text step map exceeds numerical support"));

    let mut group = GroupItem::new(ItemId(2));
    group.steps = marked_steps;
    assert!(group.validate().is_err());
    group.steps = plain_steps;
    assert!(group.validate().is_ok());
    group.steps = bad_map_steps;
    assert_eq!(group.validate(), Err("Group step map exceeds numerical support"));
}

#[test]
fn ink_profile_accounting_wire_bounds_and_fallback_requirements() {
    let geom = line_geometry(&[[0., 0.], [40., 0.]], false);
    let plain_stroke = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
    let plain_a = PathItem::new(ItemId(1), geom.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(plain_stroke.clone())])));
    let plain_b = PathItem::new(ItemId(2), geom.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(plain_stroke)])));
    let plain_obj = VectorObject::from_records(vec![Record::Path(plain_a.clone()), Record::Path(plain_b)]);
    assert_eq!(plain_obj.chunks()[0].footprint().parts.len(), 6);

    let stops = vec![
        stop(0, 0.0, [0., 0., 0., 1.], 1.0),
        stop(0, 0.5, [0., 0., 0., 1.], 0.5),
        stop(0, 1.0, [0., 0., 0., 1.], 0.25),
    ];
    let profile_a = Arc::new(InkProfile::new(stops.clone()).unwrap());
    let profile_b = Arc::new(InkProfile::new(stops).unwrap());
    assert_eq!(profile_a.wire_bound(), 16 + 3 * 29);

    let style_with = |p: Arc<InkProfile>| {
        let mut s = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
        s.ink_profile = Some(p);
        Arc::new(Style::new(vec![PaintEntry::Stroke(s)]))
    };
    let shared_obj = VectorObject::from_records(vec![
        Record::Path(PathItem::new(ItemId(1), geom.clone(), style_with(profile_a.clone()))),
        Record::Path(PathItem::new(ItemId(2), geom.clone(), style_with(profile_a.clone()))),
    ]);
    let separate_obj = VectorObject::from_records(vec![
        Record::Path(PathItem::new(ItemId(1), geom.clone(), style_with(profile_a.clone()))),
        Record::Path(PathItem::new(ItemId(2), geom.clone(), style_with(profile_b))),
    ]);
    let shared_charge = crate::history_budget::Accounting::default().charge_vector(&shared_obj);
    let separate_charge = crate::history_budget::Accounting::default().charge_vector(&separate_obj);
    let expected_live = 2 * std::mem::size_of::<usize>() + std::mem::size_of::<InkProfile>() + std::mem::size_of_val(profile_a.stops());
    assert_eq!(separate_charge - shared_charge, expected_live);
    assert_eq!(shared_obj.chunks()[0].footprint().bytes - plain_obj.chunks()[0].footprint().bytes, 2 * profile_a.wire_bound());
    assert_eq!(shared_obj.chunks()[0].wire_bound() - plain_obj.chunks()[0].wire_bound(), 2 * profile_a.wire_bound());
    assert_eq!(
        record_wire_bound(&shared_obj.chunks()[0].records()[0]) - record_wire_bound(&plain_obj.chunks()[0].records()[0]),
        profile_a.wire_bound()
    );

    let mut flow_only = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
    flow_only.set_ink(vec![
        stop(0, 0.0, [0., 0., 0., 1.], 1.0),
        stop(0, 1.0, [0., 0., 0., 1.], 0.25),
    ], 1).unwrap();
    assert!(flow_only.ink_profile.is_some());
    let marked_path = PathItem::new(ItemId(2), geom.clone(), Arc::new(Style::new(vec![PaintEntry::Stroke(flow_only.clone())])));
    assert!(path_uses_newer_required(&marked_path));

    let mixed = VectorObject::from_records(vec![Record::Path(plain_a.clone()), Record::Path(marked_path.clone())]);
    assert!(mixed.uses_newer_required() && mixed.needs_fallback() && mixed.needs_fallback_capture());
    let captured = mixed.with_captured_fallback(fallback_pic(), Affine64::default()).unwrap();
    assert!(!captured.needs_fallback_capture());

    let removed = captured.replace([(captured.find(ItemId(2)).unwrap(), None)]);
    assert!(!removed.uses_newer_required() && !removed.needs_fallback() && removed.fallback().is_none());

    let mut collapsed = flow_only;
    collapsed.set_ink(vec![stop(0, 0.0, [0., 0., 0., 1.], 0.25)], 1).unwrap();
    assert!(collapsed.ink_profile.is_none());
    let replaced_path = PathItem { style: Arc::new(Style::new(vec![PaintEntry::Stroke(collapsed)])), ..marked_path };
    let replaced = captured.with_paths([(captured.find(ItemId(2)).unwrap(), replaced_path)]).unwrap();
    assert!(!replaced.uses_newer_required() && !replaced.needs_fallback() && replaced.fallback().is_none());

    let mut inside_ignored = Stroke::new(Paint::color(RgbColor::BLACK), 4.);
    inside_ignored.ink_profile = Some(profile_a);
    let guarded = PathItem::new(ItemId(9), geom, Arc::new(Style::new(vec![
        PaintEntry::Opaque(OpaqueRecord { kind: kind_word(60) | IGNORABLE | PARENT, id: 0, properties: Arc::from([]) }),
        PaintEntry::Stroke(inside_ignored),
        PaintEntry::Opaque(OpaqueRecord { kind: 0, id: 0, properties: Arc::from([]) }),
    ])));
    assert!(!path_uses_newer_required(&guarded));
}
