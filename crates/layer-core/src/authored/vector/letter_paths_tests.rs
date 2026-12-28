use super::*;
use crate::{authored::vector::{VectorIndex, region::{flatten_geometry, normalize_shape}}, color::RgbColor};

const RED: RgbColor = RgbColor { rgba: [0.8, 0.1, 0.1, 1.], ..RgbColor::BLACK };

fn square(back: bool) -> TextOutline {
    let mut corners = [[0., -0.75], [1., -0.75], [1., 0.25], [0., 0.25]];
    if back { corners.reverse(); }
    let [start, rest @ ..] = corners;
    TextOutline { rule: FillRule::NonZero, contours: [OutlineContour { start, segments: rest.map(OutlineSegment::Line).into() }].into() }
}
fn round() -> TextOutline {
    let k = 0.276;
    TextOutline { rule: FillRule::NonZero, contours: [OutlineContour { start: [0.5, -1.], segments: [
        OutlineSegment::Cubic([0.5 + k, -1.], [1., -0.5 - k], [1., -0.5]), OutlineSegment::Cubic([1., -0.5 + k], [0.5 + k, 0.], [0.5, 0.]),
        OutlineSegment::Cubic([0.5 - k, 0.], [0., -0.5 + k], [0., -0.5]), OutlineSegment::Cubic([0., -0.5 - k], [0.5 - k, -1.], [0.5, -1.]),
    ].into() }].into() }
}
fn fill(color: RgbColor) -> PaintEntry { PaintEntry::Fill(Fill { paint: Paint::color(color), unknown: None }) }
fn stroke(width: f64) -> PaintEntry { PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), width)) }
fn draw(letters: impl IntoIterator<Item = u64>, paints: Vec<PaintEntry>) -> ResultDraw {
    ResultDraw::Shape { coverage: letters.into_iter().map(CoverageRef::Instance).collect(), paints: Arc::new(Style::new(paints)) }
}

fn lettered(outlines: Vec<TextOutline>, letters: &[(u64, f64)], ink: Vec<ResultDraw>, placement: Affine64) -> (VectorObject, ItemId) {
    let words = "SEASIDE"[..letters.len()].to_owned();
    let font = FontDescriptor { families: [Arc::from("Any")].into(), ..FontDescriptor::default() };
    let story = Story::plain(&words, font, CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let whole = ResultRef { base: TextRange::new(0, words.len() as u64), aux: None };
    let clusters = letters.iter().enumerate().map(|(at, &(_, x))| {
        let stop = |offset: usize, x: f64, affinity| CaretStop { offset: offset as u64, caret: [x, 0.], affinity };
        ResultCluster {
            fragment: 0, source: ResultRef { base: TextRange::new(at as u64, 1), aux: None }, primary_face: None, bidi_level: 0, origin: [x, 0.], advance: [20., 0.],
            stops: [stop(at, x, CaretAffinity::Downstream), stop(at + 1, x + 20., CaretAffinity::Upstream)].into(),
        }
    }).collect();
    let empty = Arc::<str>::from("");
    let result = TextResult {
        consumed: whole.base, faces: Box::default(),
        fragments: [ResultFragment { source: whole, origin: [0., 0.], tangent: [1., 0.], ascent: 15., descent: 5., row: 0, region: 0 }].into(),
        clusters,
        playback: TextPlayback {
            stamp: ResultStamp { mode: ResultMode::Native, composer: "test".into(), shaper: empty.clone(), unicode: empty, data_hash: None },
            outlines: outlines.into(),
            instances: letters.iter().map(|&(outline, x)| ResultInstance { outline, glyph: None, cluster: None, transform: Affine64([20., 0., 0., 20., x, 0.]) }).collect(),
            ink: ink.into(), silhouette: (0..letters.len() as u64).map(CoverageRef::Instance).collect(),
        },
        fit: 1., hints: Box::default(), unknown_ignorable: Box::default(),
    };
    VectorObject::default().with_text(&story, &Frame::point(), &result, &[], placement).unwrap()
}
fn paths(object: &VectorObject) -> Vec<&PathItem> { object.records().filter_map(|(_, record)| record.path()).collect() }
fn covered(path: &PathItem) -> f64 {
    let mut edge = 0;
    let shape = flatten_geometry(&path.geometry, path.fill_rule, |p| p, 0.001, &mut edge);
    area(&normalize_shape(&shape.rings, shape.rule)).abs()
}
fn close(a: f64, b: f64) -> bool { (a - b).abs() <= b.abs() * 0.003 + 0.02 }

#[test]
fn every_letter_becomes_a_path_where_it_was() {
    let (object, id) = lettered(vec![square(false), round()], &[(0, 0.), (1, 30.), (0, 60.)], vec![draw(0..3, vec![fill(RED)])], Affine64([0., 2., -2., 0., 100., 50.]));
    let was = object.items_bounds(&[id].into()).unwrap();
    let (object, made) = object.text_to_paths(id).unwrap();
    let paths = paths(&object);
    assert_eq!(made, paths.iter().map(|path| path.id).collect::<Vec<_>>());
    assert_eq!(paths.iter().map(|path| path.geometry.hull()).collect::<Vec<_>>(), [[90., 50., 130., 90.], [100., 110., 140., 150.], [90., 170., 130., 210.]]);
    assert_eq!((paths[1].geometry.anchor_count(), paths[1].geometry.subpaths()[0].anchor(0).kind), (4, AnchorKind::SMOOTH), "the curves stay curves");
    assert!(object.text_item(id).is_none());
    let is = object.items_bounds(&made.into_iter().collect()).unwrap();
    assert!(is[0] >= was[0] - 0.01 && is[3] <= was[3] + 0.01);
}

#[test]
fn an_outline_around_joined_letters_stays_one_outline_and_stretches_with_them() {
    let ink = || vec![draw(0..3, vec![stroke(4.), fill(RED)])];
    let (object, id) = lettered(vec![square(false)], &[(0, 0.), (0, 20.), (0, 40.)], ink(), Affine64([2., 0., 0., 1., 0., 0.]));
    let (object, _) = object.text_to_paths(id).unwrap();
    let [front @ .., back] = &paths(&object)[..] else { panic!("letters in front of an outline") };
    assert!(front.len() == 3 && front.iter().chain([back]).all(|path| path.style.strokes().next().is_none()));
    assert!(close(front.iter().map(|path| covered(path)).sum(), 60. * 20. * 2.));
    assert!(close(covered(back), (64. * 24. - 56. * 16.) * 2.), "{}", covered(back));
    let (object, id) = lettered(vec![square(false)], &[(0, 0.), (0, 40.), (0, 80.)], ink(), Affine64([3., 0., 0., 3., 0., 0.]));
    let (object, _) = object.text_to_paths(id).unwrap();
    assert_eq!(paths(&object).iter().map(|path| path.style.strokes().next().unwrap().width).collect::<Vec<_>>(), [12.; 3], "letters that stand apart keep a live outline");
}

#[test]
fn an_outline_that_meets_the_next_one_stays_live_on_the_curves() {
    let ink = || vec![draw(0..3, vec![stroke(4.), fill(RED)])];
    let letters = [(0, 0.), (1, 22.), (0, 44.)];
    let (object, id) = lettered(vec![round(), square(false)], &letters, ink(), Affine64([0., 3., -3., 0., 0., 0.]));
    let (object, _) = object.text_to_paths(id).unwrap();
    let widths: Vec<_> = paths(&object).iter().map(|path| (path.geometry.anchor_count(), path.style.strokes().next().map(|stroke| stroke.width))).collect();
    assert_eq!(widths, [[(4, None); 3], [(4, Some(12.)); 3]].concat(), "letters in front of their outlines");
    let (object, id) = lettered(vec![square(false)], &letters.map(|(_, x)| (0, x)), ink(), Affine64([2., 0., 0., 1., 0., 0.]));
    let (object, _) = object.text_to_paths(id).unwrap();
    assert!(paths(&object)[3..].iter().all(|path| path.geometry.anchor_count() == 8 && close(covered(path), (24. * 24. - 16. * 16.) * 2.)));
    let glass = Stroke::new(Paint::color(RgbColor { rgba: [0., 0., 0., 0.5], ..RED }), 4.);
    let (object, id) = lettered(vec![square(false)], &letters.map(|(_, x)| (0, x)), vec![draw(0..3, vec![PaintEntry::Stroke(glass)])], Affine64([2., 0., 0., 1., 0., 0.]));
    let (object, _) = object.text_to_paths(id).unwrap();
    let [one] = paths(&object)[..] else { panic!("one path, so that the overlap is not painted twice") };
    assert!(close(covered(one), (3. * (24. * 24. - 16. * 16.) - 2. * 2. * 24.) * 2.), "{}", covered(one));
}

#[test]
fn a_letter_is_outlined_alike_whichever_way_it_is_turned() {
    let (object, id) = lettered(vec![round(), square(true)], &[(0, 0.)], vec![draw([0], vec![fill(RED)])], Affine64::default());
    let mut playback = drawn(object.text_item(id).unwrap()).unwrap().clone();
    let places = [[20., 0., 0., 20., 5., 5.], [12., 16., -16., 12., 30., 0.], [-20., 0., 0., 20., 60., 0.], [20., 0., 6., 20., 90., 0.], [20., 0., 0., 9., 120., 0.]];
    playback.instances = places.iter().flat_map(|place| [0, 1].map(|outline| ResultInstance { outline, glyph: None, cluster: None, transform: Affine64(*place) })).collect();
    let baked = LetterPaths { playback: &playback, maps: Vec::new(), placement: Affine64::default(), silhouette: [0.; 4], next: 1 };
    let (outline, mut known) = (Stroke::new(Paint::color(RED), 3.), Strokes::new());
    for at in 0..places.len() as u64 * 2 {
        let letter = baked.letter(at, 0).unwrap();
        let (shared, own) = (baked.stroked(&letter, 0, &outline, 0.01, &mut known), stroke_rings(&letter.shape.rings, &outline, 0.01));
        assert!(area(&shared) > 0. && close(area(&shared), area(&own)), "{at}: {} {}", area(&shared), area(&own));
        assert!(room_of(&shared).iter().zip(room_of(&own)).all(|(a, b)| (a - b).abs() < 0.02), "{at}: {:?} {:?}", room_of(&shared), room_of(&own));
    }
    assert_eq!(known.len(), 6, "turned and mirrored letters share the work");
}

#[test]
fn bent_and_distorted_letters_become_the_curves_that_are_drawn() {
    let (object, id) = lettered(vec![round()], &[(0, 0.), (0, 30.), (0, 60.)], vec![draw(0..3, vec![stroke(2.), fill(RED)])], Affine64([1., 0., 0., 1., 40., 60.]));
    let shaped = object.bend_text(id, Some((1, false, 0.5))).unwrap().distort_text(id, Some([[0., 0.], [120., 10.], [110., 70.], [0., 60.]])).unwrap();
    let mut index = VectorIndex::default();
    let maps = shaped.text_item(id).unwrap().maps();
    let (baked, _) = shaped.text_to_paths(id).unwrap();
    let paths = paths(&baked);
    assert_eq!(paths.len(), 6, "three letters in front of their outlines");
    assert!(paths[..3].iter().all(|path| path.geometry.anchor_count() < 40), "curves, not a chain of short lines");
    for (at, inside) in [([10., -10.], true), ([40., -10.], true), ([70., -4.], true), ([25., -10.], false), ([55., -1.], false)] {
        let [x, y] = maps.iter().try_fold(at, |p, map| map.map(p)).unwrap();
        assert_eq!(index.hit(&baked, [x + 40., y + 60.], 0.).is_some(), inside, "{at:?}");
    }
}

#[test]
fn letters_that_see_through_stay_together_whichever_way_they_are_drawn() {
    let glass = RgbColor { rgba: [1., 0., 0., 0.5], ..RED };
    let (object, id) = lettered(vec![square(false), square(true)], &[(0, 0.), (1, 10.)], vec![draw(0..2, vec![fill(glass)])], Affine64::default());
    let (object, _) = object.text_to_paths(id).unwrap();
    let [one] = paths(&object)[..] else { panic!("one path, so that the overlap is not painted twice") };
    assert!(close(covered(one), 30. * 20.), "{}", covered(one));
    let faint = ResultDraw::Group { opacity: 0.4, children: vec![draw([0], vec![fill(RED)]), draw([1], vec![fill(RgbColor::BLACK)])].into() };
    let (object, id) = lettered(vec![square(false)], &[(0, 0.), (0, 10.)], vec![faint], Affine64::default());
    let (object, made) = object.text_to_paths(id).unwrap();
    let records: Vec<&Record> = object.records().map(|(_, record)| record).collect();
    let [Record::Group(group), Record::Path(front), Record::Path(back), Record::End] = records[..] else { panic!("{records:?}") };
    assert_eq!((group.opacity, made), (0.4, vec![group.id]));
    assert_eq!((front.geometry.hull()[0], back.geometry.hull()[0]), (10., 0.));
}

#[test]
fn letters_drawn_as_pictures_stay_a_text() {
    let picture = ResultDraw::Image { media_key: 0, transform: Affine64::default(), sampling: ImageSampling::Linear, cluster: None, glyph: None };
    assert!(!only_curves(&[ResultDraw::Group { opacity: 1., children: [picture].into() }]));
    let (object, id) = lettered(vec![square(false)], &[(0, 0.)], Vec::new(), Affine64::default());
    assert!(!object.text_is_curves(id) && object.text_to_paths(id).is_err());
}
