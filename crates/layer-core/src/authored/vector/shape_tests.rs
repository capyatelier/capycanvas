use super::*;
use crate::authored::vector::{Affine64, Anchor, FillRule, Paint, PaintEntry, PathGeometry, PathItem, Stroke, Style, Subpath, VectorIndex};

const LETTER: f64 = 20.;

fn story(words: &str) -> Story {
    let font = FontDescriptor {
        families: [Arc::from("Any")].into(), subfamily: None, postscript: None, version: None, weight: None, width: None, slant: None, face: None, digest: None, catalog: None,
    };
    Story::plain(words, font, CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap()
}

fn line(words: &str, mode: ResultMode) -> TextResult {
    let whole = ResultRef { base: TextRange::new(0, words.len() as u64), aux: None };
    let clusters = (0..words.len()).map(|at| {
        let x = at as f64 * LETTER;
        let stop = |offset: usize, x: f64, affinity| CaretStop { offset: offset as u64, caret: [x, 0.], affinity };
        ResultCluster {
            fragment: 0, source: ResultRef { base: TextRange::new(at as u64, 1), aux: None }, primary_face: None, bidi_level: 0, origin: [x, 0.], advance: [LETTER, 0.],
            stops: [stop(at, x, CaretAffinity::Downstream), stop(at + 1, x + LETTER, CaretAffinity::Upstream)].into(),
        }
    }).collect();
    let empty = Arc::<str>::from("");
    let letter = TextOutline {
        rule: FillRule::NonZero,
        contours: [OutlineContour { start: [0., -15.], segments: [[20., -15.], [20., 5.], [0., 5.]].map(OutlineSegment::Line).into() }].into(),
    };
    let instances = (0..words.len()).map(|at| ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64([1., 0., 0., 1., at as f64 * LETTER, 0.]) }).collect();
    TextResult {
        consumed: whole.base, faces: Box::default(),
        fragments: [ResultFragment { source: whole, origin: [0., 0.], tangent: [1., 0.], ascent: 15., descent: 5., row: 0, region: 0 }].into(),
        clusters,
        playback: TextPlayback {
            stamp: ResultStamp { mode, composer: "test".into(), shaper: empty.clone(), unicode: empty, data_hash: None },
            outlines: [letter].into(), instances, ink: Box::default(), silhouette: Box::default(),
        },
        fit: 1., hints: Box::default(), unknown_ignorable: Box::default(),
    }
}

fn words(text: &str, mode: ResultMode) -> (VectorObject, ItemId) {
    VectorObject::default().with_text(&story(text), &Frame::point(), &line(text, mode), &[], Affine64([1., 0., 0., 1., 100., 100.])).unwrap()
}
fn bend_rect(object: &VectorObject, id: ItemId) -> [f64; 4] {
    let Some(StepOp::Bend { rect, .. }) = object.text_item(id).unwrap().bend() else { panic!("no bend") };
    *rect
}

#[test]
fn bent_words_are_picked_and_measured_where_they_are_drawn() {
    let (flat, id) = words("TITLES", ResultMode::Native);
    let mut index = VectorIndex::default();
    assert_eq!(index.hit(&flat, [105., 98.], 0.), Some(id));
    let bent = flat.bend_text(id, Some((1, false, 0.5))).unwrap();
    assert_eq!(bend_rect(&bent, id), [0., -15., 120., 20.]);
    let maps = bent.text_item(id).unwrap().maps();
    let shown = |p: Point| maps.iter().try_fold(p, |p, map| map.map(p)).map(|[x, y]| [x + 100., y + 100.]).unwrap();
    for at in [[2., 0.], [60., -10.], [118., 0.]] { assert_eq!(index.hit(&bent, shown(at), 0.), Some(id), "{at:?}"); }
    assert_eq!(index.hit(&bent, [160., 100.], 0.), None, "the words have left their old place");
    let bounds = bent.items_bounds(&[id].into()).unwrap();
    assert!(bounds[1] < 85. && bounds[3] - bounds[1] > 30., "{bounds:?}");
    assert_eq!(index.within(&bent, bounds.map(f64::floor).map(|v| v + 1.)), Default::default());
    assert_eq!(index.within(&bent, [bounds[0] - 1., bounds[1] - 1., bounds[2] + 1., bounds[3] + 1.]), [id].into());
    assert_eq!(bent.bend_text(id, None).unwrap(), flat);
}

#[test]
fn a_bend_follows_new_words_and_perspective_stays_on_its_wall() {
    let (flat, id) = words("SEA", ResultMode::Native);
    let wall = [[0., -30.], [60., -15.], [60., 5.], [0., 20.]];
    let shaped = flat.distort_text(id, Some(wall)).unwrap().bend_text(id, Some((4, false, 0.2))).unwrap();
    let entries = &shaped.text_item(id).unwrap().steps.as_ref().unwrap().entries;
    assert!(is_bend(&entries[0]) && matches!(entries[1], StepEntry::Contents { .. }) && is_wall(&entries[2]) && entries.len() == 3);
    let retyped = shaped.replace_text(id, &story("SEAHOUSE"), &Frame::point(), &line("SEAHOUSE", ResultMode::Native), &[], Affine64([1., 0., 0., 1., 100., 100.])).unwrap();
    assert_eq!((bend_rect(&shaped, id), bend_rect(&retyped, id)), ([0., -15., 60., 20.], [0., -15., 160., 20.]));
    assert_eq!(retyped.text_item(id).unwrap().steps.as_ref().unwrap().entries[2], entries[2]);
    let emptied = retyped.replace_text(id, &story(""), &Frame::point(), &TextResult { fragments: Box::default(), clusters: Box::default(), ..line("", ResultMode::Native) }, &[], Affine64([1., 0., 0., 1., 100., 100.])).unwrap();
    assert_eq!(bend_rect(&emptied, id), bend_rect(&retyped, id), "a bend without words waits where it was");
    assert_eq!(bend_rect(&retype(&emptied, id, "SEA", 1.), id), [0., -15., 60., 20.], "and covers the next words");
    let wider = retyped.replace_text(id, &story("SEAHOUSE"), &Frame::point(), &line("SEAHOUSE", ResultMode::Native), &[], Affine64([1., 0., 0., 1., 70., 110.])).unwrap();
    let corners = |object: &VectorObject| { let text = object.text_item(id).unwrap(); text.corners().unwrap().map(|corner| text.placement.map(corner)) };
    assert_eq!(corners(&wider), corners(&retyped), "the wall stays when the corner of the words goes elsewhere");
    assert_eq!(shaped.distort_text(id, None).unwrap().bend_text(id, None).unwrap().text_item(id).unwrap().steps, None);
    assert!(flat.distort_text(id, Some([wall[0], wall[2], wall[1], wall[3]])).is_err());
}

fn retype(object: &VectorObject, id: ItemId, text: &str, size: f64) -> VectorObject {
    let mut result = line(text, ResultMode::Native);
    for cluster in &mut result.clusters { (cluster.origin, cluster.advance) = (cluster.origin.map(|v| v * size), cluster.advance.map(|v| v * size)); }
    for fragment in &mut result.fragments { (fragment.ascent, fragment.descent) = (fragment.ascent * size, fragment.descent * size); }
    object.replace_text(id, &story(text), &Frame::point(), &result, &[], object.text_item(id).unwrap().placement).unwrap()
}
fn covering(object: &VectorObject, id: ItemId, rect: [f64; 4]) -> VectorObject {
    let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect };
    object.set_item_steps(id, Some(Arc::new(StepList::new([StepEntry::Map { op: Arc::new(bend), unknown: None }, StepEntry::Contents { unknown: None }].into())))).unwrap()
}

#[test]
fn an_area_of_its_own_keeps_its_share_of_the_words() {
    let (flat, id) = words("SEAS", ResultMode::Native);
    let area = [-8., -11., 100., 14.];
    let wide = covering(&flat, id, area);
    assert_eq!(bend_rect(&retype(&wide, id, "SEAS", 1.), id), area);
    let longer = retype(&wide, id, "SEASIDES", 1.);
    assert_eq!(bend_rect(&longer, id), [-16., -11., 200., 14.]);
    let larger = retype(&longer, id, "SEASIDES", 2.5);
    assert_eq!(bend_rect(&larger, id), [-40., -27.5, 500., 35.]);
    let back = bend_rect(&retype(&retype(&larger, id, "SEASIDES", 1.), id, "SEAS", 1.), id);
    assert!(back.iter().zip(area).all(|(back, area)| (back - area).abs() < 1e-9), "{back:?}");
    let narrow = bend_rect(&retype(&covering(&flat, id, [70., -5., 10., 2.]), id, "S", 0.1), id);
    assert!(narrow[2] > 0. && narrow[3] > 0., "{narrow:?}");
}

#[test]
fn an_area_waits_until_there_are_words_to_compare() {
    let (picture, id) = words("SEAS", ResultMode::SourcePixels);
    let without_lines = TextResult { fragments: Box::default(), clusters: Box::default(), ..line("SEAS", ResultMode::SourcePixels) };
    let picture = picture.replace_text(id, &story("SEAS"), &Frame::point(), &without_lines, &[], Affine64::default()).unwrap();
    let area = [-8., -11., 100., 14.];
    let laid_out = retype(&covering(&picture, id, area), id, "SEAS", 1.);
    assert_eq!(bend_rect(&laid_out, id), area);
    assert_eq!(bend_rect(&retype(&laid_out, id, "SEASIDES", 1.), id), [-16., -11., 200., 14.]);
}

#[test]
fn a_box_of_a_set_height_bends_as_a_whole() {
    let (_, id) = words("SEA", ResultMode::Native);
    let boxed = |sizing| VectorObject::default().with_text(&story("SEA"), &Frame { sizing, ..Frame::box_frame(300., 200.) }, &line("SEA", ResultMode::Native), &[], Affine64::default()).unwrap().0;
    let rect = |sizing| bend_rect(&boxed(sizing).bend_text(id, Some((1, false, 0.1))).unwrap(), id);
    assert_eq!((rect(None), rect(Some(BoxSizing::AutoBlock))), ([0., 0., 300., 200.], [0., -15., 60., 20.]));
}

#[test]
fn a_finished_picture_shows_its_words_unbent() {
    let (picture, id) = words("SEA", ResultMode::SourcePixels);
    let bent = picture.bend_text(id, Some((1, false, 0.5))).unwrap();
    assert!(bent.text_item(id).unwrap().maps().is_empty());
    assert_eq!(bent.items_bounds(&[id].into()), picture.items_bounds(&[id].into()));
}

fn guide(id: u64, y: f64) -> Record {
    let geometry = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., y]), Anchor::corner([200., y])], false)]).unwrap();
    Record::Path(PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(crate::color::RgbColor::BLACK), 2.))]))))
}

#[test]
fn a_text_takes_the_place_of_a_path_in_its_group_and_order() {
    let object = VectorObject::from_records(vec![guide(1, 0.), guide(2, 40.), guide(3, 80.)]);
    let (object, group) = object.group_items(&[ItemId(1), ItemId(2)].into()).unwrap();
    let object = object.place_item(group, Affine64([1., 0., 0., 1., 30., 500.])).unwrap();
    let mut index = VectorIndex::default();
    let (found, plane) = index.line_at(&object, [90., 543.], 5.).unwrap();
    assert_eq!((found, plane), (ItemId(2), Affine64([1., 0., 0., 1., 30., 500.])));
    assert!(index.line_at(&object, [90., 550.], 5.).is_none());
    let frame = Frame::path(object.path_for_text(found).unwrap().geometry.clone());
    let (object, text) = object.text_for_path(found, &story("SEA"), &frame, &line("SEA", ResultMode::Native), &[], Affine64::default()).unwrap();
    assert!(object.find(found).is_none() && object.outer_placement(text) == Some(plane));
    let order: Vec<ItemId> = object.records().filter_map(|(_, record)| record.id()).collect();
    assert_eq!(order, [group, ItemId(1), text, ItemId(3)]);
    assert!(object.text_for_path(text, &story("SEA"), &frame, &line("SEA", ResultMode::Native), &[], Affine64::default()).is_err());
}

#[test]
fn a_text_plane_finds_its_way_back_through_bend_corners_and_place() {
    let (flat, id) = words("TITLES", ResultMode::Native);
    let shaped = flat.bend_text(id, Some((1, false, 0.4))).unwrap().distort_text(id, Some([[0., 0.], [150., 20.], [140., 90.], [10., 60.]])).unwrap();
    let plane = TextPlane::new(shaped.text_item(id).unwrap().maps(), shaped.text_room(id).unwrap(), Affine64([0., 2., -2., 0., 100., 50.]));
    for at in [[0., 0.], [60., -10.], [118., 4.]] {
        let [x, y] = plane.unmap(plane.map(at).unwrap()).unwrap();
        assert!((x - at[0]).hypot(y - at[1]) < 0.01, "{at:?} {x} {y}");
    }
}
