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

fn ink_path(id: u64, subpaths: Vec<Subpath>, width: f64, space: RgbSpace, color: [f32; 4], stops: Vec<InkStop>) -> PathItem {
    let geom = Arc::new(PathGeometry::new(subpaths).unwrap());
    let mut stroke = Stroke::new(Paint::color(RgbColor::new(space, color).unwrap()), width);
    if !stops.is_empty() { stroke.set_ink(stops, geom.segment_count()).unwrap(); }
    PathItem::new(ItemId(id), geom, Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
}

fn line_subpath(pts: &[[f64; 2]], closed: bool) -> Subpath {
    Subpath::new(&pts.iter().copied().map(Anchor::corner).collect::<Vec<_>>(), closed)
}

fn ink_of(path: &PathItem) -> &InkProfile { path.style.strokes().next().unwrap().ink_profile.as_deref().unwrap() }

fn assert_stop_near(actual: InkStop, rgba: [f32; 4], flow: f32) {
    for i in 0..4 { assert!((actual.rgba[i] - rgba[i]).abs() < 1e-4, "ch {i}: actual={actual:?} want={rgba:?}"); }
    assert!((actual.flow - flow).abs() < 1e-4, "flow: actual={actual:?} want={flow}");
}

#[test]
fn ink_point_insert_delete_and_erase_keep_ramps_jumps_crowded_stops_and_atomic_failures() {
    let red = [1., 0., 0., 1.];
    let blue = [0., 0., 1., 1.];
    let green = [0., 1., 0., 1.];

    let ramp = ink_path(1, vec![line_subpath(&[[0., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, blue, 0.0),
    ]);
    assert!(ramp.style.strokes().next().unwrap().profile.is_none());
    let inserted = ramp.with_anchor_inserted(0, 0, 0.25).unwrap();
    let ip = ink_of(&inserted);
    assert_stop_near(ip.at(0, 0.0), red, 1.0);
    assert_stop_near(ip.at(0, 1.0), [0.75, 0., 0.25, 1.], 0.75);
    assert_stop_near(ip.at(1, 0.0), [0.75, 0., 0.25, 1.], 0.75);
    assert_stop_near(ip.at(1, 1.0), blue, 0.0);

    let with_interior = ink_path(2, vec![line_subpath(&[[0., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.2, green, 0.5),
        stop(0, 1.0, blue, 0.0),
    ]);
    let cut_interior = with_interior.with_anchor_inserted(0, 0, 0.25).unwrap();
    let cip = ink_of(&cut_interior);
    assert!(cip.segment_stops(0).iter().any(|s| (s.t - 0.8).abs() < 1e-5 && s.rgba == green && s.flow == 0.5));
    assert_stop_near(cip.at(0, 0.8), green, 0.5);

    let three_seg = ink_path(3, vec![line_subpath(&[[0., 0.], [30., 0.], [60., 0.], [90., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(2, 1.0, blue, 0.0),
    ]);
    let del_mid = three_seg.without_anchors(&[AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap().unwrap();
    let dip = ink_of(&del_mid);
    assert_stop_near(dip.at(0, 0.0), red, 1.0);
    assert_stop_near(dip.at(0, 0.5), [2. / 3., 0., 1. / 3., 1.], 2. / 3.);
    assert_stop_near(dip.at(0, 1.0), [1. / 3., 0., 2. / 3., 1.], 1. / 3.);
    assert_stop_near(dip.at(1, 0.0), [1. / 3., 0., 2. / 3., 1.], 1. / 3.);
    assert_stop_near(dip.at(1, 1.0), blue, 0.0);

    let jump_two = ink_path(30, vec![line_subpath(&[[0., 0.], [100., 0.], [200., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, red, 1.0),
        stop(1, 0.0, blue, 0.25),
        stop(1, 1.0, blue, 0.25),
    ]);
    let jump_del = jump_two.without_anchors(&[AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap().unwrap();
    let jip = ink_of(&jump_del);
    assert_stop_near(jip.at(0, 0.25), red, 1.0);
    assert_stop_near(jip.at(0, f64::from(0.5f32.next_down())), red, 1.0);
    assert_stop_near(jip.at(0, 0.5), blue, 0.25);
    assert_stop_near(jip.at(0, 0.75), blue, 0.25);

    let closed_quad = ink_path(4, vec![line_subpath(&[[0., 0.], [40., 0.], [40., 40.], [0., 40.]], true)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(1, 0.5, green, 0.0),
        stop(3, 1.0, blue, 1.0),
    ]);
    let del_seam = closed_quad.without_anchors(&[AnchorRef { subpath: 0, anchor: 0 }].into()).unwrap().unwrap();
    let sip = ink_of(&del_seam);
    assert_stop_near(sip.at(0, 0.5), green, 0.0);
    let orig_3_0 = ink_of(&closed_quad).at(3, 0.0);
    assert_stop_near(sip.at(2, 0.0), orig_3_0.rgba, orig_3_0.flow);
    assert_stop_near(sip.at(2, f64::from(0.5f32.next_down())), blue, 1.0);
    assert_stop_near(sip.at(2, 0.5), red, 1.0);
    assert!(sip.at(2, 0.25).rgba[2] > 0.5 && sip.at(2, 0.25).rgba[0] < 0.05, "arriving half ramps to blue: {:?}", sip.at(2, 0.25));
    assert!(sip.at(2, 0.75).rgba[0] > 0.5, "leaving half starts from red: {:?}", sip.at(2, 0.75));

    let sparse_ramp = ink_path(31, vec![line_subpath(&[[0., 0.], [10., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 0.0),
        stop(1, 1.0, red, 1.0),
    ]);
    let sparse_del = sparse_ramp.without_anchors(&[AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap().unwrap();
    let t_at_10 = 0.5 - ((1.0 - 2.0 * 0.1f64).asin() / 3.0).sin();
    assert!((ink_of(&sparse_del).at(0, t_at_10).flow - 0.5).abs() < 1e-3, "sparse ramp at x=10: {:?}", ink_of(&sparse_del).at(0, t_at_10));

    let two_sub = ink_path(5, vec![
        line_subpath(&[[0., 0.], [50., 0.]], false),
        line_subpath(&[[0., 40.], [50., 40.], [100., 40.]], false),
    ], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, red, 1.0),
        stop(1, 0.0, green, 0.25),
        stop(2, 1.0, blue, 0.75),
    ]);
    let drop_first = two_sub.without_anchors(&[AnchorRef { subpath: 0, anchor: 0 }, AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap().unwrap();
    let fip = ink_of(&drop_first);
    assert_stop_near(fip.at(0, 0.0), green, 0.25);
    assert_stop_near(fip.at(1, 1.0), blue, 0.75);

    let thin_interior = ink_path(20, vec![line_subpath(&[[0., 0.], [100., 0.]], false)], 0.02, RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.2, green, 0.5),
        stop(0, 1.0, blue, 0.0),
    ]);
    let erased = thin_interior.erased(&Eraser { from: [15.625, -1.], to: [15.625, 1.], radius: 0.001 }, None).unwrap();
    assert_eq!(erased.len(), 2);
    assert!(ink_of(&erased[0]).segment_stops(0).iter().any(|s| (s.t - 0.8).abs() < 0.01 && s.rgba == green));
    assert_stop_near(ink_of(&erased[0]).at(0, 1.0), [0., 0.9375, 0.0625, 1.], 0.46875);
    assert_stop_near(ink_of(&erased[1]).at(0, 0.0), [0., 0.9375, 0.0625, 1.], 0.46875);

    let tiny = 1.0f32.next_down();
    let crowded_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.0f32.next_up(), green, 0.2),
        stop(0, 0.0f32.next_up().next_up(), blue, 0.4),
        stop(0, tiny.next_down(), green, 0.6),
        stop(0, tiny, red, 0.8),
        stop(0, 1.0, blue, 1.0),
    ]).unwrap();
    let seg_line = Segment { from: [0., 0.], control: [[0., 0.], [100., 0.]], to: [100., 0.] };
    let mut crowded_out = Vec::new();
    carry_ink(&crowded_ip, &[Origin { segment: 0, from: 0., to: 1. }], 0, Some((&[seg_line], &[seg_line])), &mut crowded_out);
    let crowded_prof = InkProfile::new(crowded_out.clone()).unwrap();
    assert_eq!(crowded_prof.stops().len(), 6);
    assert_eq!(crowded_out[0].t, 0.0);
    assert_eq!(crowded_out.last().unwrap().t, 1.0);
    assert_stop_near(crowded_out[0], red, 1.0);
    assert_stop_near(crowded_out[1], green, 0.2);
    assert_stop_near(crowded_out[2], blue, 0.4);
    assert_stop_near(crowded_out[3], green, 0.6);
    assert_stop_near(crowded_out[4], red, 0.8);
    assert_stop_near(crowded_out[5], blue, 1.0);

    let fine_stop_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.0005, red, 0.0),
        stop(0, 1.0, red, 1.0),
    ]).unwrap();
    let mut fine_out = Vec::new();
    carry_ink(&fine_stop_ip, &[Origin { segment: 0, from: 0., to: 1. }], 0, Some((&[seg_line], &[seg_line])), &mut fine_out);
    let fine_prof = InkProfile::new(fine_out).unwrap();
    assert!(fine_prof.stops().iter().any(|s| (s.t - 0.0005).abs() < 1e-6 && s.flow == 0.0), "{:?}", fine_prof.stops());
    assert!((fine_prof.at(0, 0.5).flow - 0.5).abs() < 1e-2);

    let zero_mid_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
        stop(1, 0.0, green, 0.5), stop(1, 1.0, green, 0.5),
        stop(2, 0.0, blue, 0.25), stop(2, 1.0, blue, 0.25),
    ]).unwrap();
    let s_a = Segment { from: [0., 0.], control: [[0., 0.], [100., 0.]], to: [100., 0.] };
    let s_z = Segment { from: [100., 0.], control: [[100., 0.], [100., 0.]], to: [100., 0.] };
    let s_b = Segment { from: [100., 0.], control: [[100., 0.], [200., 0.]], to: [200., 0.] };
    let s_all = Segment { from: [0., 0.], control: [[0., 0.], [200., 0.]], to: [200., 0.] };
    let mut trailing_z = Vec::new();
    carry_ink(&zero_mid_ip, &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }], 0, Some((&[s_a, s_z], &[s_a])), &mut trailing_z);
    let tz_prof = InkProfile::new(trailing_z).unwrap();
    assert_stop_near(tz_prof.at(0, 0.0), red, 1.0);
    assert_stop_near(tz_prof.at(0, f64::from(1.0f32.next_down())), red, 1.0);
    assert_stop_near(tz_prof.at(0, 1.0), green, 0.5);

    let mut interior_z = Vec::new();
    carry_ink(&zero_mid_ip, &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }, Origin { segment: 2, from: 0., to: 1. }], 0, Some((&[s_a, s_z, s_b], &[s_all])), &mut interior_z);
    let iz_prof = InkProfile::new(interior_z).unwrap();
    assert_stop_near(iz_prof.at(0, 0.25), red, 1.0);
    assert!(iz_prof.stops().iter().any(|s| s.rgba == green && s.flow == 0.5 && (s.t - 0.5).abs() < 1e-4));
    assert_stop_near(iz_prof.at(0, 0.75), blue, 0.25);

    let yellow = [1., 1., 0., 1.];
    let zero_mid_yellow = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
        stop(1, 0.0, green, 0.5), stop(1, 0.5, yellow, 0.75), stop(1, 1.0, green, 0.5),
        stop(2, 0.0, blue, 0.25), stop(2, 1.0, blue, 0.25),
    ]).unwrap();
    let mut interior_z_two = Vec::new();
    carry_ink(&zero_mid_yellow, &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }, Origin { segment: 2, from: 0., to: 1. }], 0, Some((&[s_a, s_z, s_b], &[s_a, s_b])), &mut interior_z_two);
    let iz2_prof = InkProfile::new(interior_z_two).unwrap();
    assert_stop_near(iz2_prof.at(0, 0.5), red, 1.0);
    assert!(iz2_prof.stops().iter().any(|s| s.rgba == green && s.flow == 0.5), "green must survive two-piece boundary: {:?}", iz2_prof.stops());
    assert!(iz2_prof.stops().iter().any(|s| s.rgba == yellow && s.flow == 0.75), "mid-green yellow must survive two-piece boundary: {:?}", iz2_prof.stops());
    assert_stop_near(iz2_prof.at(1, 0.0), blue, 0.25);
    assert_stop_near(iz2_prof.at(1, 0.5), blue, 0.25);

    let joint_dip_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
        stop(1, 0.0, red, 1.0), stop(1, 0.0f32.next_up(), red, 0.0), stop(1, 1.0, red, 1.0),
    ]).unwrap();
    let two_orig = [Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }];
    for pair in [[s_a, s_b], [Segment { from: [10., 10.], control: [[10., 10.], [10., 10.]], to: [10., 10.] }; 2]] {
        let mut out = Vec::new();
        carry_ink(&joint_dip_ip, &two_orig, 0, Some((&pair, &pair)), &mut out);
        let p = InkProfile::new(out).unwrap();
        assert_eq!(p.at(0, 1.0).flow, 1.0);
        assert_eq!(p.at(1, 0.0).flow, 0.0);
        assert!((p.at(1, 0.5).flow - 0.5).abs() < 1e-4, "joint next_up dip must survive: {:?}", p.stops());
    }

    let far_dip = ink_path(32, vec![line_subpath(&[[262144., 0.], [0., 0.], [1. / 256., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(1, 0.0, red, 1.0),
        stop(1, 1.0f32.next_down(), red, 0.0),
        stop(1, 1.0, red, 1.0),
    ]);
    let far_del = far_dip.without_anchors(&[AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap().unwrap();
    let far_ip = ink_of(&far_del);
    assert!(far_ip.stops().iter().any(|s| s.flow == 0.0), "far-end next_down dip must survive: {:?}", far_ip.stops());
    assert_eq!(far_ip.at(0, 1.0).flow, 1.0);

    let mut collapsed_all = Vec::new();
    let s_col = Segment { from: [10., 10.], control: [[10., 10.], [10., 10.]], to: [10., 10.] };
    carry_ink(&zero_mid_ip, &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }], 0, Some((&[s_col, s_col], &[s_col])), &mut collapsed_all);
    let col_prof = InkProfile::new(collapsed_all).unwrap();
    assert_stop_near(col_prof.at(0, 0.25), red, 1.0);
    assert_stop_near(col_prof.at(0, 0.75), green, 0.5);

    let curve_old = Segment { from: [0., 0.], control: [[0., 100.], [100., 100.]], to: [100., 0.] };
    let (curve_n0, curve_n1) = curve_old.split(0.3);
    let curve_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.3, green, 0.5),
        stop(0, 0.7, blue, 0.25),
        stop(0, 1.0, red, 1.0),
    ]).unwrap();
    let mut curve_out = Vec::new();
    carry_ink(&curve_ip, &[Origin { segment: 0, from: 0., to: 1. }], 0, Some((&[curve_old], &[curve_n0, curve_n1])), &mut curve_out);
    let curve_prof = InkProfile::new(curve_out).unwrap();
    assert_stop_near(curve_prof.at(0, 1.0), green, 0.5);
    assert_stop_near(curve_prof.at(1, 0.0), green, 0.5);
    let t_07_on_n1 = (0.7 - 0.3) / 0.7;
    assert_stop_near(curve_prof.at(1, t_07_on_n1), blue, 0.25);

    let dense_20k = InkProfile::new((0..20_000).map(|i| stop(0, i as f32 / 20_000., [i as f32 / 20_000., 0., 1., 1.], 1.)).collect()).unwrap();
    let cuts_200: Vec<_> = (0..200).map(|i| Origin { segment: 0, from: i as f64 / 200., to: (i + 1) as f64 / 200. }).collect();
    let mut dense_out = Vec::new();
    carry_ink(&dense_20k, &cuts_200, 0, None, &mut dense_out);
    let dense_prof = InkProfile::new(dense_out).unwrap();
    assert_stop_near(dense_prof.at(100, 0.0), [0.5, 0., 1., 1.], 1.0);

    let segs_20k: Vec<_> = (0..20_000).map(|i| Segment {
        from: [i as f64, 0.], control: [[i as f64, 0.], [(i + 1) as f64, 0.]], to: [(i + 1) as f64, 0.],
    }).collect();
    let orig_20k: Vec<_> = (0..20_000u32).map(|i| Origin { segment: i, from: 0., to: 1. }).collect();
    let pieces_200: Vec<_> = (0..200).map(|i| Segment {
        from: [(i * 100) as f64, 0.], control: [[(i * 100) as f64, 0.], [((i + 1) * 100) as f64, 0.]], to: [((i + 1) * 100) as f64, 0.],
    }).collect();
    let ip_20k = InkProfile::new((0..20_000u32).map(|i| {
        let f = i as f32 / 20_000.;
        stop(i, 0.0, [f, 0., 1. - f, 1.], 1. - 0.5 * f)
    }).chain([stop(19_999, 1.0, [1., 0., 0., 1.], 0.5)]).collect()).unwrap();
    let mut fit_20k = Vec::new();
    carry_ink(&ip_20k, &orig_20k, 0, Some((&segs_20k, &pieces_200)), &mut fit_20k);
    let fit_20k_prof = InkProfile::new(fit_20k).unwrap();
    assert_stop_near(fit_20k_prof.at(0, 0.0), [0., 0., 1., 1.], 1.0);
    assert_stop_near(fit_20k_prof.at(100, 0.0), [0.5, 0., 0.5, 1.], 0.75);
    assert_stop_near(fit_20k_prof.at(199, 1.0), [1., 0., 0., 1.], 0.5);

    let s_z0 = Segment { from: [0., 0.], control: [[0., 0.], [0., 0.]], to: [0., 0.] };
    let mut lead_trail = Vec::new();
    carry_ink(
        &zero_mid_ip,
        &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }, Origin { segment: 2, from: 0., to: 1. }],
        0,
        Some((&[s_z0, s_a, s_z], &[s_z0, s_z0, s_a, s_z, s_z])),
        &mut lead_trail,
    );
    let lt_prof = InkProfile::new(lead_trail).unwrap();
    for k in [0, 1] {
        assert_stop_near(lt_prof.at(k, 0.0), red, 1.0);
        assert_stop_near(lt_prof.at(k, 1.0), red, 1.0);
    }
    assert_stop_near(lt_prof.at(2, 0.0), red, 1.0);
    assert_stop_near(lt_prof.at(2, 0.5), green, 0.5);
    assert_stop_near(lt_prof.at(2, 1.0), blue, 0.25);
    for k in [3, 4] {
        assert_stop_near(lt_prof.at(k, 0.0), blue, 0.25);
        assert_stop_near(lt_prof.at(k, 1.0), blue, 0.25);
    }

    let mut empty_mid = Vec::new();
    carry_ink(
        &zero_mid_yellow,
        &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }, Origin { segment: 2, from: 0., to: 1. }],
        0,
        Some((&[s_a, s_z, s_b], &[s_a, s_z, s_b])),
        &mut empty_mid,
    );
    let em_prof = InkProfile::new(empty_mid).unwrap();
    assert!(em_prof.segment_stops(0).iter().any(|s| s.rgba == yellow && s.flow == 0.75));
    assert_stop_near(em_prof.at(1, 0.0), blue, 0.25);
    assert_stop_near(em_prof.at(1, 1.0), blue, 0.25);
    assert_stop_near(em_prof.at(2, 0.0), blue, 0.25);

    let mut empty_mid_interp = Vec::new();
    let rb_ip = InkProfile::new(vec![stop(0, 0.0, red, 1.0), stop(0, 1.0, blue, 0.0)]).unwrap();
    carry_ink(&rb_ip, &[Origin { segment: 0, from: 0., to: 1. }], 0, Some((&[s_all], &[s_a, s_z, s_b])), &mut empty_mid_interp);
    let emi = InkProfile::new(empty_mid_interp).unwrap();
    assert_stop_near(emi.at(0, 1.0), [0.5, 0., 0.5, 1.], 0.5);
    assert_stop_near(emi.at(1, 0.0), [0.5, 0., 0.5, 1.], 0.5);
    assert_stop_near(emi.at(1, 1.0), [0.5, 0., 0.5, 1.], 0.5);
    assert_stop_near(emi.at(2, 0.0), [0.5, 0., 0.5, 1.], 0.5);

    let mut col_split = Vec::new();
    carry_ink(&rb_ip, &[Origin { segment: 0, from: 0., to: 1. }], 0, Some((&[s_col], &[s_col, s_col])), &mut col_split);
    let cs = InkProfile::new(col_split).unwrap();
    assert_stop_near(cs.at(0, 1.0), [0.5, 0., 0.5, 1.], 0.5);
    assert_stop_near(cs.at(1, 0.0), [0.5, 0., 0.5, 1.], 0.5);

    let rev_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0), stop(0, 0.3, green, 0.6), stop(0, 0.6, yellow, 0.2), stop(0, 1.0, blue, 0.0),
    ]).unwrap();
    let rev_seg = Segment { from: [80., 0.], control: [[80., 0.], [20., 0.]], to: [20., 0.] };
    let (rn0, rn1) = rev_seg.split(0.5);
    let mut rev_out = Vec::new();
    carry_ink(&rev_ip, &[Origin { segment: 0, from: 0.8, to: 0.2 }], 0, Some((&[rev_seg], &[rn0, rn1])), &mut rev_out);
    let rev_p = InkProfile::new(rev_out).unwrap();
    assert_stop_near(rev_p.at(0, 0.0), rev_ip.at(0, 0.8).rgba, rev_ip.at(0, 0.8).flow);
    assert_stop_near(rev_p.at(1, 1.0), rev_ip.at(0, 0.2).rgba, rev_ip.at(0, 0.2).flow);
    assert!(rev_p.segment_stops(0).iter().any(|s| s.rgba == yellow && s.flow == 0.2));
    assert!(rev_p.segment_stops(1).iter().any(|s| s.rgba == green && s.flow == 0.6));

    let half_down = 0.5f64.next_down();
    let near_a = Segment { from: [0., 0.], control: [[0., 0.], [half_down, 0.]], to: [half_down, 0.] };
    let near_b = Segment { from: [half_down, 0.], control: [[half_down, 0.], [1., 0.]], to: [1., 0.] };
    let exact_a = Segment { from: [0., 0.], control: [[0., 0.], [0.5, 0.]], to: [0.5, 0.] };
    let exact_b = Segment { from: [0.5, 0.], control: [[0.5, 0.], [1., 0.]], to: [1., 0.] };
    let near_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0), stop(0, 1.0, red, 1.0),
        stop(1, 0.0, blue, 0.25), stop(1, 1.0, blue, 0.25),
    ]).unwrap();
    let mut near_out = Vec::new();
    carry_ink(&near_ip, &two_orig, 0, Some((&[near_a, near_b], &[exact_a, exact_b])), &mut near_out);
    let near_p = InkProfile::new(near_out).unwrap();
    assert!(near_p.segment_stops(0).iter().any(|s| s.rgba == blue && s.flow == 0.25));
    assert_stop_near(near_p.at(0, 1.0), blue, 0.25);
    assert_stop_near(near_p.at(1, 0.0), blue, 0.25);

    let s3 = Segment { from: [0., 0.], control: [[0., 0.], [3., 0.]], to: [3., 0.] };
    let s5 = Segment { from: [3., 0.], control: [[3., 0.], [8., 0.]], to: [8., 0.] };
    let s292 = Segment { from: [8., 0.], control: [[8., 0.], [300., 0.]], to: [300., 0.] };
    let s300 = Segment { from: [0., 0.], control: [[0., 0.], [300., 0.]], to: [300., 0.] };
    let round_ip = InkProfile::new(vec![
        stop(0, 0.0, red, 1.0),
        stop(1, 0.0, red, 1.0),
        stop(1, 1.0f32.next_down(), green, 0.5),
        stop(1, 1.0, blue, 0.25),
        stop(2, 1.0, blue, 0.25),
    ]).unwrap();
    let mut round_out = Vec::new();
    carry_ink(
        &round_ip,
        &[Origin { segment: 0, from: 0., to: 1. }, Origin { segment: 1, from: 0., to: 1. }, Origin { segment: 2, from: 0., to: 1. }],
        0,
        Some((&[s3, s5, s292], &[s300])),
        &mut round_out,
    );
    let round_p = InkProfile::new(round_out).unwrap();
    assert!(round_p.stops().iter().any(|s| s.rgba == green && s.flow == 0.5));
    assert_stop_near(round_p.at(0, 0.0), red, 1.0);
    assert_stop_near(round_p.at(0, 1.0), blue, 0.25);

    let gap_piece = three_seg.erased(&Eraser { from: [15., -10.], to: [15., 10.], radius: 16. }, None).unwrap();
    assert_eq!(gap_piece.len(), 1);
    let mid_left = gap_piece[0].erased(&Eraser { from: [75., -10.], to: [75., 10.], radius: 16. }, None).unwrap();
    assert_eq!(mid_left.len(), 1);
    let mip = ink_of(&mid_left[0]);
    assert!(mip.at(0, 0.0).rgba[2] > 0.3 && mip.at(0, 1.0).rgba[2] < 0.7);
    assert!(mip.at(0, 0.0).flow > mip.at(0, 1.0).flow);

    let wiped = ramp.erased(&Eraser { from: [0., 0.], to: [100., 0.], radius: 20. }, None);
    assert_eq!(wiped, Some(Vec::new()));

    let cross = PathItem::new(ItemId(6), line_geometry(&[[50., -30.], [50., 30.]], false), ramp.style.clone());
    let trimmed = ramp.erased(&Eraser { from: [80., 0.], to: [80., 0.], radius: 5. }, Some(&[&cross])).unwrap();
    assert_eq!(trimmed.len(), 1);
    let tip = ink_of(&trimmed[0]);
    assert_stop_near(tip.at(0, 0.0), red, 1.0);
    assert!(tip.at(0, 1.0).rgba[2] > 0.4 && tip.at(0, 1.0).rgba[2] < 0.55);

    let cap = MAX_PROPERTY_BYTES / 25;
    let dense_stops: Vec<_> = (0..cap).map(|i| stop(0, 0.8 * i as f32 / cap as f32, [i as f32 / cap as f32, 0., 1. - i as f32 / cap as f32, 1.], 1.)).collect();
    let full = ink_path(7, vec![line_subpath(&[[0., 0.], [100., 0.]], false)], 0.02, RgbSpace::Srgb, red, dense_stops);
    let atomic = full.erased(&Eraser { from: [97.2, -1.], to: [97.2, 1.], radius: 0.001 }, None);
    assert!(atomic.is_none(), "remap failure must not partially delete a piece");
}

#[test]
fn ink_span_ops_reverse_close_split_reach_join_compound_release_and_translucent() {
    let red = [1., 0., 0., 1.];
    let blue = [0., 0., 1., 1.];
    let green = [0., 1., 0., 1.];

    let line = ink_path(1, vec![line_subpath(&[[0., 0.], [50., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 0.4, green, 0.0),
        stop(1, 1.0, blue, 0.5),
    ]);
    let rev = line.reversed().unwrap();
    let rip = ink_of(&rev);
    assert_stop_near(rip.at(0, 0.0), blue, 0.5);
    assert_stop_near(rip.at(1, 0.6), green, 0.0);
    assert_stop_near(rip.at(1, 1.0), red, 1.0);
    let rev2 = rev.reversed().unwrap();
    for (seg, t) in [(0, 0.0), (0, 0.4), (1, 0.5), (1, 1.0)] {
        assert_stop_near(ink_of(&rev2).at(seg, t), ink_of(&line).at(seg, t).rgba, ink_of(&line).at(seg, t).flow);
    }

    let closed = line.closed().unwrap();
    let cip = ink_of(&closed);
    assert_stop_near(cip.at(2, 0.0), blue, 0.5);
    assert_stop_near(cip.at(2, 0.5), [0.5, 0., 0.5, 1.], 0.75);
    assert_stop_near(cip.at(2, 1.0), red, 1.0);

    let two_open = ink_path(2, vec![
        line_subpath(&[[0., 0.], [50., 0.]], false),
        line_subpath(&[[0., 40.], [50., 40.], [100., 40.]], false),
    ], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, green, 0.5),
        stop(1, 0.0, green, 0.25),
        stop(2, 1.0, blue, 0.75),
    ]);
    let closed_two = two_open.closed().unwrap();
    let c2 = ink_of(&closed_two);
    assert_stop_near(c2.at(1, 0.0), green, 0.5);
    assert_stop_near(c2.at(1, 1.0), red, 1.0);
    assert_stop_near(c2.at(4, 0.0), blue, 0.75);
    assert_stop_near(c2.at(4, 1.0), green, 0.25);

    let pieces = line.split_at(&[AnchorRef { subpath: 0, anchor: 1 }].into()).unwrap();
    assert_eq!(pieces.len(), 2);
    assert_stop_near(ink_of(&pieces[0]).at(0, 0.4), green, 0.0);
    assert_stop_near(ink_of(&pieces[1]).at(0, 1.0), blue, 0.5);

    let reached = line.reaching([150., 0.]).unwrap();
    let reach_ip = ink_of(&reached);
    assert_stop_near(reach_ip.at(2, 0.0), blue, 0.5);
    assert_stop_near(reach_ip.at(2, 1.0), blue, 0.5);

    let a_plain = ink_path(10, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 4., RgbSpace::Srgb, red, vec![]);
    let p3_blue = [0., 0., 0.8, 0.75];
    let b_p3 = ink_path(11, vec![line_subpath(&[[50., 0.], [100., 0.]], false)], 4., RgbSpace::DisplayP3, blue, vec![
        stop(0, 0.0, p3_blue, 0.6),
        stop(0, 1.0, [0.2, 0.8, 0., 0.5], 0.2),
    ]);
    let touching = a_plain.joined_ends(&b_p3, true, false, 0.5).unwrap();
    let tip = ink_of(&touching);
    let expected_p3_srgb = crate::color::rgb::apply(RgbSpace::DisplayP3.linear_transform(RgbSpace::Srgb), [0., 0., 0.8]);
    assert_stop_near(tip.at(0, 1.0), red, 1.0);
    assert_stop_near(tip.at(1, 0.0), [expected_p3_srgb[0] as f32, expected_p3_srgb[1] as f32, expected_p3_srgb[2] as f32, 0.75], 0.6);

    let b_far = ink_path(12, vec![line_subpath(&[[100., 0.], [150., 0.]], false)], 4., RgbSpace::Srgb, blue, vec![
        stop(0, 0.0, blue, 0.0),
        stop(0, 1.0, green, 1.0),
    ]);
    let bridged = a_plain.joined_ends(&b_far, true, false, 0.5).unwrap();
    let bip = ink_of(&bridged);
    assert_stop_near(bip.at(0, 1.0), red, 1.0);
    assert_stop_near(bip.at(1, 0.5), [0.5, 0., 0.5, 1.], 0.5);
    assert_stop_near(bip.at(2, 0.0), blue, 0.0);

    let cont = line.joined_ends(&b_far, true, true, 0.5).unwrap();
    let cont_ip = ink_of(&cont);
    assert_stop_near(cont_ip.at(3, 0.0), green, 1.0);
    assert_stop_near(cont_ip.at(3, 1.0), blue, 0.0);

    let zero_w = ink_path(13, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 0., RgbSpace::Srgb, red, vec![]);
    let joined_zero = zero_w.joined_ends(&b_p3, true, false, 0.5).unwrap();
    assert_eq!(joined_zero.style.strokes().next().unwrap().width, 4.);
    assert!(joined_zero.style.strokes().next().unwrap().ink_profile.is_some());

    let dot = Subpath::new(&[Anchor::corner([0., 40.])], false);
    let dot_and_ramp = ink_path(14, vec![dot, line_subpath(&[[0., 0.], [50., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(1, 1.0, blue, 0.0),
    ]);
    let released = dot_and_ramp.released().unwrap();
    assert_eq!(released.len(), 2);
    assert!(released[0].validate().is_ok());
    assert!(released[0].style.strokes().next().unwrap().ink_profile.is_none());
    assert_stop_near(ink_of(&released[1]).at(0, 0.0), red, 1.0);
    assert_stop_near(ink_of(&released[1]).at(1, 1.0), blue, 0.0);

    let comp = PathItem::compound(&[a_plain.clone(), b_p3.clone()]).unwrap();
    assert_stop_near(ink_of(&comp).at(0, 1.0), red, 1.0);
    assert_stop_near(ink_of(&comp).at(1, 0.0), [expected_p3_srgb[0] as f32, expected_p3_srgb[1] as f32, expected_p3_srgb[2] as f32, 0.75], 0.6);

    let opaque_flow = ink_path(15, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, red, 0.5),
    ]);
    let opaque_alpha = ink_path(16, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, [1., 0., 0., 0.5], 1.0),
    ]);
    let fully_opaque = ink_path(17, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 4., RgbSpace::Srgb, red, vec![
        stop(0, 0.0, red, 1.0),
        stop(0, 1.0, blue, 1.0),
    ]);
    assert!(opaque_flow.style.translucent());
    assert!(opaque_alpha.style.translucent());
    assert!(!fully_opaque.style.translucent());

    let fill_only = PathItem::new(
        ItemId(18),
        Arc::new(PathGeometry::new(vec![line_subpath(&[[100., 0.], [150., 0.]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::new(RgbSpace::Srgb, green).unwrap()), unknown: None })])),
    );
    let joined_fill_only = line.joined_ends(&fill_only, true, false, 0.5).unwrap();
    let dest_srgb = line.style.strokes().next().unwrap().paint.rgb().unwrap().linear_in(RgbSpace::Srgb).unwrap();
    assert_stop_near(ink_of(&joined_fill_only).at(2, 0.0), dest_srgb, 1.0);
    assert_stop_near(ink_of(&joined_fill_only).at(2, 1.0), dest_srgb, 1.0);

    let grad_other = PathItem::new(
        ItemId(19),
        Arc::new(PathGeometry::new(vec![line_subpath(&[[100., 0.], [150., 0.]], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::Gradient {
            gradient: Arc::new(super::super::text::Gradient {
                kind: super::super::text::GradientKind::Linear { start: [0., 0.], end: [100., 0.] },
                box_mode: super::super::text::GradientBox::Absolute,
                spread: super::super::text::GradientSpread::Pad,
                mix: super::super::text::GradientMix::Linear,
                transform: crate::Affine64([1., 0., 0., 1., 0., 0.]),
                stops: vec![
                    (0., RgbColor::new(RgbSpace::Srgb, red).unwrap()),
                    (1., RgbColor::new(RgbSpace::Srgb, blue).unwrap()),
                ].into(),
            }),
            unknown: None,
        }, 4.))])),
    );
    let comp_grad = PathItem::compound(&[line.clone(), grad_other.clone()]).unwrap();
    assert_stop_near(ink_of(&comp_grad).at(2, 0.0), dest_srgb, 1.0);
    assert_stop_near(ink_of(&comp_grad).at(2, 1.0), dest_srgb, 1.0);

    let grad_dest_join = grad_other.joined_ends(&line, true, false, 0.5).unwrap();
    assert!(grad_dest_join.style.strokes().next().unwrap().ink_profile.is_none());
    assert!(matches!(grad_dest_join.style.strokes().next().unwrap().paint, Paint::Gradient { .. }));

    let overflow_p3 = ink_path(20, vec![line_subpath(&[[50., 0.], [100., 0.]], false)], 4., RgbSpace::DisplayP3, blue, vec![
        stop(0, 0.0, [f32::MAX, 0., 0., 1.], 1.0),
        stop(0, 1.0, blue, 1.0),
    ]);
    assert!(a_plain.joined_ends(&overflow_p3, true, false, 0.5).is_err());

    let plain_one = ink_path(21, vec![line_subpath(&[[0., 0.], [50., 0.]], false)], 4., RgbSpace::Srgb, red, vec![]);
    let plain_two = ink_path(22, vec![line_subpath(&[[50., 0.], [100., 0.]], false)], 4., RgbSpace::Srgb, blue, vec![]);
    let plain_ins = plain_one.with_anchor_inserted(0, 0, 0.5).unwrap();
    assert!(Arc::ptr_eq(&plain_ins.style, &plain_one.style));
    let plain_join = plain_one.joined_ends(&plain_two, true, false, 0.5).unwrap();
    assert!(plain_join.style.strokes().next().unwrap().ink_profile.is_none());
    assert_eq!(plain_join.style.strokes().next().unwrap().paint.rgb(), plain_one.style.strokes().next().unwrap().paint.rgb());
    let plain_rev = plain_one.reversed().unwrap();
    assert!(!path_uses_newer_required(&plain_rev) && plain_rev.style.strokes().next().unwrap().ink_profile.is_none());
}
