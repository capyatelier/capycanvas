use super::values::DecodeError;
use super::vector_records::*;
use crate::authored::vector::*;
use crate::color::RgbColor;
use std::{collections::BTreeSet, sync::Arc};
use crate::authored::Affine64;

fn color(r: f32) -> Paint { Paint::color(RgbColor::new(Default::default(), [r, 0.25, 0.5, 1.]).unwrap()) }
fn line(id: u64, points: &[[f64; 2]], width: f64) -> Record {
    let anchors: Vec<_> = points.iter().map(|p| Anchor::new(*p, [-1., 0.5], [1., -0.5], AnchorKind::SMOOTH)).collect();
    let geometry = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();
    let mut stroke = Stroke::new(color(0.1), width);
    stroke.cap = Cap::Round;
    stroke.join = Join::Round;
    stroke.profile = Some(Arc::new(WidthProfile::new(vec![
        WidthKnot::new(0, 0., 0., 0.),
        WidthKnot::new(0, 0.5, 1., 0.5),
        WidthKnot::new(points.len().saturating_sub(2) as u32, 1., 0.2, 0.2),
    ]).unwrap()));
    Record::Path(PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))
}
fn shape(id: u64) -> Record {
    let square = [[0., 0.], [10., 0.], [10., 10.], [0., 10.]].map(Anchor::corner);
    let hole = [[3., 3.], [3., 7.], [7., 7.], [7., 3.]].map(Anchor::corner);
    let geometry = PathGeometry::new(vec![Subpath::new(&square, true), Subpath::new(&hole, true)]).unwrap();
    let mut stroke = Stroke::new(color(0.9), 2.);
    stroke.miter_limit = 10.;
    let mut path = PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: color(0.4), unknown: None }), PaintEntry::Stroke(stroke)])));
    path.fill_rule = FillRule::EvenOdd;
    path.name = Some("Badge".into());
    path.hidden = true;
    path.locked = true;
    Record::Path(path)
}
fn chunk(records: Vec<Record>) -> VectorChunk { VectorChunk::new(records) }
fn round_trip(records: Vec<Record>) -> (Vec<u8>, VectorChunk) {
    let original = chunk(records);
    let bytes = encode_chunk(&original);
    let decoded = decode_chunk(&bytes, original.records().len(), &mut Reading::default()).unwrap();
    assert_eq!(decoded, original);
    assert_eq!(encode_chunk(&decoded), bytes);
    (bytes, decoded)
}
fn record_bytes(kind: u64, id: u64, properties: &[(u64, Vec<u8>)]) -> Vec<u8> {
    let mut props = Vec::new();
    for (tag, value) in properties { put_varuint(&mut props, *tag); put_varuint(&mut props, value.len() as u64); props.extend_from_slice(value); }
    let mut out = Vec::new();
    put_varuint(&mut out, kind);
    if kind != 0 { put_varuint(&mut out, id); put_varuint(&mut out, props.len() as u64); out.extend(props); }
    out
}
fn geometry_bytes() -> Vec<u8> {
    let Record::Path(path) = line(1, &[[0., 0.], [5., 5.]], 3.) else { unreachable!() };
    encode_geometry(&path.geometry)
}
fn is_unsupported(result: Result<VectorChunk, DecodeError>) -> bool { matches!(result, Err(DecodeError::Unsupported(_))) }
fn is_invalid(result: Result<VectorChunk, DecodeError>) -> bool { matches!(result, Err(DecodeError::Invalid(_))) }

#[test]
fn every_v0_property_round_trips_canonically() {
    let dot = Record::Path(PathItem::new(ItemId(3), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([4., 4.])], false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke { cap: Cap::Square, join: Join::Bevel, ..Stroke::new(color(0.), 6.) })]))));
    let empty = Record::Path(PathItem::new(ItemId(4), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([1., 2.]), Anchor::corner([3., 4.])], false)]).unwrap()), Arc::default()));
    let linear = Record::Path(PathItem::new(ItemId(5), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([1., 2.])], false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::from_linear(Default::default(), [0.123_456_7, 0.5, 0.25, 0.75]).unwrap()), unknown: None })]))));
    round_trip(vec![line(1, &[[0., 0.], [10., 4.], [20., 0.]], 4.), shape(2), dot, empty, linear]);
}

#[test]
fn defaults_are_omitted_and_framing_is_minimal() {
    let (bytes, _) = round_trip(vec![Record::Path(PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.])], false)]).unwrap()), Arc::default()))]);
    assert_eq!(bytes.len(), 1 + 1 + 1 + 2 + 3 + 3);
}

#[test]
fn long_paths_keep_runs_of_256_and_edit_one_run() {
    let anchors: Vec<_> = (0..1000).map(|i| Anchor::corner([f64::from(i), 0.])).collect();
    let subpath = Subpath::new(&anchors, false);
    assert_eq!(subpath.runs().iter().map(|r| r.len()).collect::<Vec<_>>(), vec![256, 256, 256, 232]);
    let edited = subpath.with_anchor(600, Anchor::corner([-1., -1.]));
    for (index, (a, b)) in subpath.runs().iter().zip(edited.runs()).enumerate() { assert_eq!(Arc::ptr_eq(a, b), index != 2); }
    assert_eq!(edited.anchor(600).point(), [-1., -1.]);
    assert_eq!(edited.anchors().rev().nth(999).unwrap().point(), [0., 0.]);
    round_trip(vec![Record::Path(PathItem::new(ItemId(1), Arc::new(PathGeometry::new(vec![edited]).unwrap()), Arc::default()))]);
}

#[test]
fn unknown_ignorable_data_survives_and_required_data_is_unsupported() {
    let geometry = geometry_bytes();
    let keep = tag_word(900, IGNORABLE | COPY_SAFE, ValueClass::Data);
    let volatile = tag_word(901, IGNORABLE, ValueClass::Nested);
    let nested = record_bytes(kind_word(77) | IGNORABLE, 0, &[(tag_word(903, IGNORABLE, ValueClass::Items), vec![42])]);
    let bytes = record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (keep, vec![1, 2, 3]), (volatile, nested.clone())]);
    let chunk = decode_chunk(&bytes, 1, &mut Reading::default()).unwrap();
    assert_eq!(encode_chunk(&chunk), bytes);
    let Record::Path(path) = &chunk.records()[0] else { panic!() };
    let moved = path.with_geometry(path.geometry.clone());
    assert_eq!(moved.unknown.as_ref().unwrap().iter().map(|p| p.tag).collect::<Vec<_>>(), vec![keep]);
    let renamed = PathItem { name: Some("Renamed".into()), ..path.clone() };
    assert_eq!(renamed.unknown, path.unknown);

    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (tag_word(902, 0, ValueClass::Data), vec![])]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (tag_word(902, IGNORABLE | 16, ValueClass::Data), vec![])]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (WIDTH, 1f64.to_le_bytes().to_vec())]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(kind_word(50), 3, &[]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(kind_word(50) | IGNORABLE | KIND_PARENT | 8, 3, &[]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(kind_word(50) | COPY_SAFE, 3, &[]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (FILL_RULE, vec![7])]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry), (FILL_RULE, vec![0, 0])]), 1, &mut Reading::default())));
}

#[test]
fn unknown_parents_are_atomic_and_may_span_chunks() {
    let parent = kind_word(60) | IGNORABLE | COPY_SAFE | KIND_PARENT;
    let mut first = record_bytes(parent, 11, &[]);
    first.extend(encode_chunk(&chunk(vec![line(12, &[[0., 0.], [1., 1.]], 1.)])));
    let mut second = record_bytes(0, 0, &[]);
    second.extend(encode_chunk(&chunk(vec![line(13, &[[2., 2.], [3., 3.]], 1.)])));
    let chunks = decode_object(&[(&first, 2), (&second, 2)], &mut Reading::default()).unwrap();
    assert!(matches!(chunks[0].records()[0], Record::Opaque(_)));
    assert!(matches!(chunks[0].records()[1], Record::Opaque(_)), "children of an unknown parent stay uninterpreted");
    assert!(matches!(chunks[1].records()[0], Record::End));
    assert!(matches!(chunks[1].records()[1], Record::Path(_)));
    assert_eq!(encode_chunk(&chunks[0]), first);
    assert_eq!(encode_chunk(&chunks[1]), second);
    assert!(matches!(decode_object(&[(&first, 2)], &mut Reading::default()), Err(DecodeError::Invalid(_))));
    assert!(matches!(decode_object(&[(&second, 2)], &mut Reading::default()), Err(DecodeError::Invalid(_))));
}

#[test]
fn extreme_geometry_integers_are_refused_without_overflow() {
    for value in [i64::MIN, i64::MAX, -(1 << 31), 1 << 31] {
        for header in [0, 1, 2, 3] {
            let mut geometry = vec![1, 1, 0, header];
            put_zigzag(&mut geometry, value);
            put_zigzag(&mut geometry, 0);
            let extra = usize::from(header & 2 != 0) * 2 + usize::from(header & 1 != 0) * 2;
            geometry.extend(std::iter::repeat_n(0, extra));
            assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 1, &[(GEOMETRY, geometry)]), 1, &mut Reading::default())));
        }
    }
    for value in [i64::MIN, i64::MAX] {
        let mut geometry = vec![1, 1, 0, 1, 0, 0];
        put_zigzag(&mut geometry, value);
        put_zigzag(&mut geometry, 0);
        assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 1, &[(GEOMETRY, geometry)]), 1, &mut Reading::default())));
    }
}

#[test]
fn malformed_framing_is_invalid() {
    let good = encode_chunk(&chunk(vec![line(1, &[[0., 0.], [3., 1.]], 2.)]));
    for cut in 1..good.len() { assert!(decode_chunk(&good[..cut], 1, &mut Reading::default()).is_err(), "truncated at {cut}"); }
    assert!(is_invalid(decode_chunk(&good, 2, &mut Reading::default())));
    let mut padded = good.clone();
    padded.push(0);
    assert!(is_invalid(decode_chunk(&padded, 1, &mut Reading::default())));
    let mut overlong = vec![PATH as u8 | 0x80, 0];
    overlong.extend_from_slice(&good[1..]);
    assert!(is_invalid(decode_chunk(&overlong, 1, &mut Reading::default())));
    let geometry = geometry_bytes();
    assert!(is_invalid(decode_chunk(&record_bytes(PATH, 8, &[(FILL_RULE, vec![1]), (GEOMETRY, geometry.clone())]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, geometry.clone()), (GEOMETRY, geometry.clone())]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(PATH, 0, &[(GEOMETRY, geometry.clone())]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(PATH, 8, &[]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(PATH | IGNORABLE, 8, &[(GEOMETRY, geometry.clone())]), 1, &mut Reading::default())));
    let mut far = vec![1, 1, 0, 0];
    put_zigzag(&mut far, 1 << 31);
    put_zigzag(&mut far, 0);
    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 8, &[(GEOMETRY, far)]), 1, &mut Reading::default())));
    let two = [encode_chunk(&chunk(vec![line(1, &[[0., 0.], [1., 1.]], 1.)])), encode_chunk(&chunk(vec![line(1, &[[0., 0.], [1., 1.]], 1.)]))];
    assert!(matches!(decode_object(&[(&two[0], 1), (&two[1], 1)], &mut Reading::default()), Err(DecodeError::Invalid(_))));
}

#[test]
fn seeded_byte_mutations_never_panic_and_decode_to_stable_records() {
    let records = vec![line(1, &[[0., 0.], [3., 1.], [9., -4.]], 2.), shape(2), Record::Path(live(3, ShapeKind::Rectangle { radii: [4.; 4] })), Record::Path(live(4, ShapeKind::Ellipse))];
    let good = encode_chunk(&chunk(records.clone()));
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state };
    let mut decoded = 0;
    for _ in 0..20_000 {
        let mut bytes = good.clone();
        for _ in 0..1 + next() % 4 {
            let at = (next() as usize) % bytes.len().max(1);
            match next() % 5 {
                0 => bytes[at] ^= 1 << (next() % 8),
                1 => bytes[at] = 0xff,
                2 => { let end = (at + 1 + (next() as usize) % 12).min(bytes.len()); bytes.drain(at..end); }
                3 => { let end = (at + 1 + (next() as usize) % 12).min(bytes.len()); let copy = bytes[at..end].to_vec(); bytes.splice(at..at, copy); }
                _ => bytes.splice(at..at, [0xff, 0xff, 0xff, 0xff, 0x0f]).for_each(drop),
            }
            if bytes.is_empty() { break; }
        }
        let Ok(chunk) = decode_chunk(&bytes, records.len(), &mut Reading::default()) else { continue };
        decoded += 1;
        let again = encode_chunk(&chunk);
        assert_eq!(decode_chunk(&again, chunk.records().len(), &mut Reading::default()).as_ref(), Ok(&chunk));
        assert_eq!(encode_chunk(&decode_chunk(&again, chunk.records().len(), &mut Reading::default()).unwrap()), again);
    }
    assert!(decoded > 0, "some mutations land in values that stay valid");
}

#[test]
fn registry_numbers_are_unique_and_listed() {
    let listed: Vec<String> = include_str!("vector_numbers.tsv").lines().filter(|l| !l.starts_with('#')).map(str::to_owned).collect();
    let mut generated = Vec::new();
    for (space, table, shift) in [("kind", KINDS, 4), ("tag", TAGS, 5)] {
        let mut previous = 0u64;
        for number in table {
            let value = number.word >> shift;
            assert!(value > previous, "{space} numbers are strictly increasing and nonzero");
            previous = value;
            generated.push(format!("{space}\t{value}\t{}\t{}\t{}", number.word & ((1 << shift) - 1), number.name, number.since));
        }
    }
    assert_eq!(generated, listed, "update vector_numbers.tsv by appending; never renumber");
}

#[test]
fn seeded_unknown_properties_survive_every_position() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state };
    for _ in 0..200 {
        let number = 1000 + next() % 1000;
        let flags = next() % 4;
        let class = [ValueClass::Data, ValueClass::Items, ValueClass::Nested][(next() % 3) as usize];
        let value = match class {
            ValueClass::Items => (0..next() % 3).fold(Vec::new(), |mut list, _| { put_varuint(&mut list, 1 + next() % 1000); list }),
            ValueClass::Nested => record_bytes(kind_word(500 + next() % 50) | IGNORABLE, next(), &[]),
            _ => (0..next() % 9).map(|_| next() as u8).collect(),
        };
        let tag = tag_word(number, flags, class);
        let bytes = record_bytes(PATH, 1 + next() % 1000, &[(GEOMETRY, geometry_bytes()), (tag, value)]);
        let decoded = decode_chunk(&bytes, 1, &mut Reading::default());
        if flags & IGNORABLE == 0 { assert!(is_unsupported(decoded)); continue; }
        let chunk = decoded.unwrap();
        assert_eq!(encode_chunk(&chunk), bytes);
        let Record::Path(path) = &chunk.records()[0] else { panic!() };
        let kept = path.with_style(path.style.clone()).unknown.is_some();
        assert_eq!(kept, flags & COPY_SAFE != 0);
    }
}

#[test]
fn chunk_edits_rewrite_only_touched_chunks() {
    let object = VectorObject::from_records((1..=200).map(|i| line(i, &[[0., 0.], [i as f64, 1.]], 1.)).collect());
    assert!(object.chunks().iter().all(|c| c.records().len() <= CHUNK_RECORDS));
    assert_eq!(object.path_count(), 200);
    let target = object.find(ItemId(150)).unwrap();
    let edited = object.replace([(target, Some(line(150, &[[5., 5.], [6., 6.]], 3.)))]);
    for (index, (a, b)) in object.chunks().iter().zip(edited.chunks()).enumerate() { assert_eq!(a.same_owner(b), index != target.chunk as usize); }
    let removed = object.replace([(target, None)]);
    assert_eq!(removed.path_count(), 199);
    assert!(removed.find(ItemId(150)).is_none());
    let mut drawn = VectorObject::default();
    for i in 0..300 { drawn = drawn.insert_front(vec![line(1000 + i, &[[0., 0.], [1., 1.]], 1.)]); }
    assert_eq!(drawn.paths().next().unwrap().1.id, ItemId(1299));
    assert!(drawn.chunks().iter().all(|c| (1..=CHUNK_RECORDS).contains(&c.records().len())));
    let before = drawn.clone();
    let after = drawn.insert_front(vec![line(5000, &[[0., 0.], [1., 1.]], 1.)]);
    assert!(before.chunks()[1..].iter().zip(&after.chunks()[after.chunks().len() - (before.chunks().len() - 1)..]).all(|(a, b)| a.same_owner(b)));
}

fn document_with_paths(count: u64) -> (crate::Editor, crate::OccurrenceHandle) {
    let artwork = crate::Artwork::new([640, 480]).unwrap();
    let mut editor = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let records = (1..=count).map(|i| if i % 7 == 0 { shape(i) } else { line(i, &[[i as f64, 3.], [i as f64 + 20., 40.], [i as f64 + 5., 90.]], 2. + (i % 5) as f64) }).collect();
    let (layer, edit) = editor.document().create_vector_layer_edit("Ink", VectorObject::from_records(records), None, 0).unwrap();
    editor.perform(edit).unwrap();
    (editor, layer)
}
fn save(editor: &crate::Editor) -> Vec<u8> {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).unwrap();
    let mut bytes = Vec::new();
    super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut bytes, &cancel).unwrap();
    bytes
}
fn open(bytes: Vec<u8>) -> crate::Artwork {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    match super::codec::open(backing, Default::default(), &cancel).unwrap() {
        super::codec::OpenOutcome::Candidate { artwork, .. } => artwork,
        outcome => panic!("{outcome:?}"),
    }
}
fn vector(artwork: &crate::Artwork) -> &VectorObject { artwork.vectors.iter().next().unwrap().2 }

#[test]
fn vector_edits_reject_identities_and_markers_that_break_the_object() {
    let (mut editor, layer) = document_with_paths(300);
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    assert!(object.chunks().len() > 3);
    let far = object.find(ItemId(290)).unwrap();
    assert!(far.chunk > 0);
    let rejected = |editor: &mut crate::Editor, next: VectorObject| {
        let edit = editor.document().vector_object_edit(layer, next).unwrap();
        assert!(editor.perform(edit).is_err());
    };
    rejected(&mut editor, object.insert_front(vec![line(290, &[[0., 0.], [1., 1.]], 1.)]));
    rejected(&mut editor, object.replace([(object.find(ItemId(2)).unwrap(), Some(line(290, &[[0., 0.], [1., 1.]], 1.)))]));
    rejected(&mut editor, object.insert_front(vec![Record::End]));
    let id = object.allocate_id();
    assert!(!object.contains(id) && object.contains(ItemId(290)));
    let drawn = object.insert_front(vec![line(id.0, &[[0., 0.], [1., 1.]], 1.)]);
    editor.perform(editor.document().vector_object_edit(layer, drawn).unwrap()).unwrap();
    assert_eq!(editor.document().scene().vector_layer(layer).unwrap().find(id), Some(Position { chunk: 0, index: 0 }));
}

#[test]
fn vector_layers_round_trip_through_packages_and_keep_unchanged_chunks() {
    let (mut editor, layer) = document_with_paths(300);
    let original = editor.document().artwork.clone();
    let reopened = open(save(&editor));
    assert_eq!(vector(&reopened), vector(&original));
    let occurrence = reopened.occurrences.iter().find(|(_, _, o)| matches!(o.content, crate::OccurrenceContent::Vector(_))).unwrap().2;
    assert_eq!(occurrence.name.as_ref(), "Ink");
    let ids: Vec<_> = vector(&reopened).chunks().iter().map(|c| c.id()).collect();
    assert_eq!(ids, vector(&original).chunks().iter().map(|c| c.id()).collect::<Vec<_>>());

    let mut reloaded = crate::Editor::new(crate::Document::from_artwork(reopened).unwrap());
    let reloaded_layer = reloaded.document().scene().order().iter().copied().find(|h| reloaded.document().scene().vector_handle(*h).is_some()).unwrap();
    let object = reloaded.document().scene().vector_layer(reloaded_layer).unwrap().clone();
    let target = object.find(ItemId(150)).unwrap();
    let edited = object.replace([(target, Some(line(150, &[[1., 1.], [2., 2.]], 9.)))]);
    reloaded.perform(reloaded.document().vector_object_edit(reloaded_layer, edited).unwrap()).unwrap();
    let saved = open(save(&reloaded));
    let before = vector(&original);
    for (index, chunk) in vector(&saved).chunks().iter().enumerate() {
        assert_eq!(chunk.id() == before.chunks()[index].id(), index != target.chunk as usize);
    }
    assert!(reloaded.undo().unwrap());
    assert_eq!(reloaded.document().scene().vector_layer(reloaded_layer).unwrap(), before);

    editor.perform(editor.document().vector_object_edit(layer, VectorObject::default()).unwrap()).unwrap();
    assert_eq!(vector(&open(save(&editor))).record_count(), 0);
}

#[test]
fn vector_history_survives_sessions_and_worker_transfer() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let (mut editor, layer) = document_with_paths(130);
    let first = editor.document().artwork.clone();
    let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![line(9000, &[[0., 0.], [50., 50.]], 4.)]);
    editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
    let drawn = editor.document().artwork.clone();
    editor.undo().unwrap();
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let mut loaded = session.load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork), vector(&first));
    loaded.editor.redo().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork), vector(&drawn));


}

#[test]
fn session_history_shares_unchanged_runs_of_vector_chunk_lists() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let (mut editor, layer) = document_with_paths(128 * CHUNK_RECORDS as u64);
    let first = editor.document().artwork.clone();
    let strokes = 40;
    for i in 0..strokes {
        let object = editor.document().scene().vector_layer(layer).unwrap().insert_front(vec![line(100_000 + i, &[[0., 0.], [50., i as f64]], 4.)]);
        editor.perform(editor.document().vector_object_edit(layer, object).unwrap()).unwrap();
    }
    let chunks = vector(&editor.document().artwork).chunks().len();
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = super::session_store::tests::SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(session.metadata()).unwrap();
    let runs = metadata["index_chunks"].as_array().unwrap();
    let listed: usize = runs.iter().map(|run| run.as_array().unwrap().len()).sum();
    let max_run = runs.iter().map(|run| run.as_array().unwrap().len()).max().unwrap_or(0);
    assert!(max_run <= chunks / 2, "{max_run} references in one run for {chunks} chunks");
    assert!(listed <= strokes as usize * max_run + 2 * chunks, "{listed} chunk references for {chunks} chunks and {max_run}-reference runs");
    let mut loaded = session.load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork), vector(&editor.document().artwork));
    for _ in 0..strokes { loaded.editor.undo().unwrap(); }
    assert_eq!(vector(&loaded.editor.document().artwork), vector(&first));
}

fn plain_line(id: u64, from: [f64; 2], to: [f64; 2], width: f64) -> PathItem {
    let geometry = PathGeometry::new(vec![Subpath::new(&[Anchor::corner(from), Anchor::corner(to)], false)]).unwrap();
    PathItem::new(ItemId(id), Arc::new(geometry), Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(color(0.1), width))])))
}

#[test]
fn hits_find_the_frontmost_visible_unlocked_path_under_the_point() {
    let Record::Path(mut badge) = shape(3) else { unreachable!() };
    (badge.hidden, badge.locked) = (false, false);
    let mut locked = plain_line(4, [0., 50.], [100., 50.], 6.);
    locked.locked = true;
    let object = VectorObject::from_records(vec![Record::Path(plain_line(1, [0., 0.], [100., 0.], 4.)), Record::Path(plain_line(2, [50., -20.], [50., 20.], 2.)), Record::Path(badge), Record::Path(locked)]);
    let mut index = VectorIndex::default();
    assert_eq!(index.hit(&object, [50., 0.], 0.), Some(ItemId(1)), "the front path wins where paths overlap");
    assert_eq!(index.hit(&object, [50., 10.], 0.), Some(ItemId(2)));
    assert_eq!(index.hit(&object, [20., 1.9], 0.), Some(ItemId(1)));
    assert_eq!(index.hit(&object, [20., 2.5], 0.), None);
    assert_eq!(index.hit(&object, [20., 2.5], 1.), Some(ItemId(1)));
    assert_eq!(index.hit(&object, [1.5, 5.], 0.), Some(ItemId(3)), "filled area");
    assert_eq!(index.hit(&object, [5., 5.], 0.), None, "even-odd hole");
    assert_eq!(index.hit(&object, [20., 50.], 0.), None, "locked paths are not picked");
}

#[test]
fn transforming_items_rewrites_only_their_chunks_and_scales_stroke_widths() {
    let object = VectorObject::from_records((1..=300).map(|i| Record::Path(plain_line(i, [i as f64, 0.], [i as f64, 10.], 2.))).collect());
    let few: BTreeSet<ItemId> = [ItemId(5), ItemId(250)].into();
    let many: BTreeSet<ItemId> = (1..=300).filter(|i| i % 3 == 0).map(ItemId).collect();
    for ids in [&few, &many] {
        let expected: BTreeSet<_> = ids.iter().map(|id| object.find(*id).unwrap()).collect();
        let found: BTreeSet<_> = object.positions(ids).into_iter().flat_map(|(c, v)| v.into_iter().map(move |i| Position { chunk: c as u32, index: i as u32 })).collect();
        assert_eq!(found, expected);
    }
    let moved = object.transform_items(&few, Affine64([2., 0., 0., 2., 1000., 0.]), true).unwrap();
    moved.validate().unwrap();
    let touched: BTreeSet<_> = few.iter().map(|id| object.find(*id).unwrap().chunk as usize).collect();
    for (index, (a, b)) in object.chunks().iter().zip(moved.chunks()).enumerate() { assert_eq!(a.same_owner(b), !touched.contains(&index)); }
    let path = moved.record(moved.find(ItemId(5)).unwrap()).unwrap().path().unwrap();
    assert_eq!(path.geometry.subpaths()[0].anchor(1).point(), [1010., 20.]);
    assert_eq!(path.style.strokes().next().unwrap().width, 4.);
    assert_eq!(moved.items_bounds(&few), Some([1002., -8., 1508., 28.]));
}

#[test]
fn path_selections_keep_only_paths_that_still_exist() {
    let (mut editor, layer) = document_with_paths(200);
    let mut working = editor.document().working.clone();
    working.vector_items = Some(crate::VectorItemSelection { layer, items: Arc::new([ItemId(3), ItemId(150), ItemId(9999)].into()) });
    editor.perform(crate::Edit::Working(working)).unwrap();
    let selected = |editor: &crate::Editor| editor.document().working.vector_items.as_ref().map(|s| s.items.iter().copied().collect::<Vec<_>>());
    assert_eq!(selected(&editor), Some(vec![ItemId(3), ItemId(150)]), "missing paths drop out of the selection");
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let removed = object.replace([(object.find(ItemId(150)).unwrap(), None)]);
    editor.perform(editor.document().vector_object_edit(layer, removed).unwrap()).unwrap();
    assert_eq!(selected(&editor), Some(vec![ItemId(3)]));
    let object = editor.document().scene().vector_layer(layer).unwrap().clone();
    let removed = object.replace([(object.find(ItemId(3)).unwrap(), None)]);
    editor.perform(editor.document().vector_object_edit(layer, removed).unwrap()).unwrap();
    assert_eq!(selected(&editor), None, "an empty path selection clears");
}

fn live(id: u64, kind: ShapeKind) -> PathItem { rotated(id, kind, 0.3) }
fn rotated(id: u64, kind: ShapeKind, rotation: f64) -> PathItem {
    let shape = LiveShape { kind, center: [120., 80.], size: [90., 40.], rotation };
    let base = PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0.; 2])], false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: color(0.4), unknown: None })])));
    base.with_shape(shape).unwrap()
}
fn near(a: &PathGeometry, b: &PathGeometry) -> bool {
    a.anchor_count() == b.anchor_count() && a.subpaths().iter().zip(b.subpaths()).all(|(a, b)| a.anchors().zip(b.anchors()).all(|(a, b)|
        a.bits().iter().zip(b.bits()).all(|(x, y)| f64::from((x - y).abs()) <= 3. / GRID)))
}

#[test]
fn live_shapes_round_trip_and_detach_when_a_foreign_writer_changed_their_geometry() {
    let shapes = vec![Record::Path(live(1, ShapeKind::Rectangle { radii: [0., 6., 12., 3.] })), Record::Path(live(2, ShapeKind::Ellipse))];
    let (bytes, decoded) = round_trip(shapes.clone());
    for (record, original) in decoded.records().iter().zip(&shapes) {
        let (path, original) = (record.path().unwrap(), original.path().unwrap());
        assert_eq!(path.shape, original.shape);
        assert!(near(&path.geometry, &path.shape.as_ref().unwrap().geometry().unwrap()));
    }
    assert!(!bytes.is_empty());
    let Record::Path(edited) = &shapes[0] else { unreachable!() };
    let recipe = encode_shape(edited.shape.as_ref().unwrap(), fingerprint(edited));
    let moved = PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([5., 5.])], false)]).unwrap();
    let stale = record_bytes(PATH, 1, &[(GEOMETRY, encode_geometry(&moved)), (STYLE, encode_style(&edited.style)), (LIVE_SHAPE, recipe)]);
    let reopened = decode_chunk(&stale, 1, &mut Reading::default()).unwrap();
    let path = reopened.records()[0].path().unwrap();
    assert_eq!(path.shape, None, "a recipe whose fingerprint no longer matches detaches");
    assert_eq!(*path.geometry, moved, "and leaves the geometry unchanged");
}

#[test]
fn polygons_and_stars_keep_their_recipe_through_turns_flips_and_stretches() {
    let corners = |geometry: &PathGeometry| { let mut p: Vec<[f64; 2]> = geometry.subpaths()[0].anchors().map(|a| a.point()).collect(); p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))); p };
    let regridded = |a: Vec<[f64; 2]>, b: Vec<[f64; 2]>| a.len() == b.len() && a.iter().zip(&b).all(|(a, b)| (0..2).all(|i| (a[i] - b[i]).abs() <= 3. / GRID));
    let polygon = LiveShape { kind: ShapeKind::Polygon { corners: 5 }, center: [50., 50.], size: [40., 40.], rotation: 0. };
    let star = LiveShape { kind: ShapeKind::Star { points: 5, inner: 0.5 }, ..polygon };
    for (shape, count) in [(polygon, 5), (star, 10)] {
        let geometry = shape.geometry().unwrap();
        assert_eq!(geometry.anchor_count(), count);
        assert!(geometry.subpaths()[0].closed);
        let top = geometry.subpaths()[0].anchor(0).point();
        assert!((top[0] - 50.).abs() < 1e-9 && (top[1] - 30.).abs() < 1e-9, "the first corner is at the top: {top:?}");
        for affine in [Affine64([1., 0., 0., -1., 0., 100.]), Affine64([-1., 0., 0., 1., 100., 0.]), Affine64([0., 1., -1., 0., 100., 0.]), Affine64([2., 0., 0., 1., 0., 0.])] {
            let moved = shape.transformed(affine).expect("a frame-aligned map keeps the recipe");
            assert!(regridded(corners(&moved.geometry().unwrap()), corners(&geometry.transformed(|p| affine.map(p)).unwrap())), "{affine:?}");
        }
    }
    let inner = |shape: &LiveShape| { let p = shape.geometry().unwrap().subpaths()[0].anchor(1).point(); (p[0] - 50.).hypot(p[1] - 50.) };
    assert!((inner(&star) - 10.).abs() <= 1. / GRID, "inner points sit at half the radius");
    for kind in [ShapeKind::Polygon { corners: 2 }, ShapeKind::Star { points: 101, inner: 0.5 }, ShapeKind::Star { points: 5, inner: 0. }] {
        assert!(!kind.valid() && LiveShape { kind, ..polygon }.geometry().is_err(), "{kind:?}");
    }
    let records: Vec<Record> = [polygon, star].into_iter().enumerate().map(|(i, shape)| {
        let Record::Path(path) = line(i as u64 + 1, &[[0., 0.], [1., 1.]], 2.) else { unreachable!() };
        Record::Path(path.with_shape(shape).unwrap())
    }).collect();
    let (bytes, decoded) = round_trip(records.clone());
    assert_eq!(decoded.records(), &records[..], "polygon and star recipes reopen");
    assert_eq!(encode_chunk(&decoded), bytes);
}

#[test]
fn transforms_keep_live_shapes_they_can_express_and_drop_the_rest() {
    let rounded = live(1, ShapeKind::Rectangle { radii: [4., 0., 8., 2.] });
    for affine in [Affine64([1., 0., 0., 1., 30., -12.]), Affine64([0.8, 0.6, -0.6, 0.8, 5., 9.]), Affine64([-1.5, 0., 0., 1.5, 400., 0.])] {
        let moved = rounded.transformed(affine, true).unwrap();
        let shape = moved.shape.as_ref().expect("similarities keep the recipe");
        assert!(near(&normalized(&moved.geometry), &normalized(&shape.geometry().unwrap())), "{affine:?}");
    }
    let stretched = rounded.transformed(Affine64([2., 0., 0., 1., 0., 0.]), true).unwrap();
    assert_eq!(stretched.shape, None, "uneven scale cannot keep rounded corners");
    let plain = rotated(2, ShapeKind::Rectangle { radii: [0.; 4] }, 0.).transformed(Affine64([2., 0., 0., 1., 0., 0.]), true).unwrap();
    assert!(plain.shape.is_some(), "a square-cornered rectangle stretches along its own axes");
    assert!(live(3, ShapeKind::Ellipse).transformed(Affine64([2., 0., 0., 1., 0., 0.]), true).unwrap().shape.is_none(), "stretching across a rotated frame shears it");
    assert!(rounded.with_style(Arc::new(Style::default())).shape.is_some(), "restyling keeps the recipe");
    assert!(rounded.with_geometry(rounded.geometry.clone()).shape.is_none(), "editing geometry detaches it");
}
fn normalized(geometry: &PathGeometry) -> PathGeometry {
    let mut points: Vec<[f64; 2]> = geometry.subpaths()[0].anchors().map(|a| a.point()).collect();
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    PathGeometry::new(vec![Subpath::new(&points.into_iter().map(Anchor::corner).collect::<Vec<_>>(), true)]).unwrap()
}

#[test]
fn vector_fixture_reopens_every_feature_and_saves_byte_for_byte() {
    let bytes = include_bytes!("codec/fixtures/vector-objects.capy").to_vec();
    let editor = crate::Editor::new(crate::Document::from_artwork(open(bytes.clone())).unwrap());
    let scene = editor.document().scene();
    let layer = |name: &str| scene.order().iter().find(|h| scene.occurrence(**h).unwrap().name.as_ref() == name).and_then(|h| scene.vector_layer(*h)).unwrap().clone();
    let shapes = layer("Shapes");
    let paths: Vec<PathItem> = shapes.paths().map(|(_, p)| p.clone()).collect();
    assert_eq!(paths.len(), 11);
    assert!(matches!(paths[0].shape.as_deref(), Some(LiveShape { kind: ShapeKind::Rectangle { .. }, .. })) && paths[0].name.as_deref() == Some("Badge"));
    assert!(matches!(paths[0].style.entries[..], [PaintEntry::Stroke(_), PaintEntry::Fill(_)]), "a stroke below a fill");
    assert!(matches!(paths[1].shape.as_deref(), Some(LiveShape { kind: ShapeKind::Ellipse, .. })));
    assert_eq!(paths[2].fill_rule, FillRule::EvenOdd);
    assert_eq!(paths[2].geometry.subpaths().len(), 2);
    let strokes: Vec<&Stroke> = paths.iter().flat_map(|p| p.style.strokes()).collect();
    for cap in [Cap::Butt, Cap::Round, Cap::Square] { assert!(strokes.iter().any(|s| s.cap == cap)); }
    for join in [Join::Miter, Join::Round, Join::Bevel] { assert!(strokes.iter().any(|s| s.join == join)); }
    assert!(strokes.iter().filter_map(|s| s.profile.as_ref()).any(|p| p.knots().iter().any(|k| k.left() != k.right())), "a one-sided width profile");
    assert!(paths.iter().any(|p| p.geometry.anchor_count() == 1), "a dot");
    assert!(paths.iter().any(|p| p.hidden) && paths.iter().any(|p| p.locked));
    let hatching = layer("Hatching");
    assert_eq!((hatching.path_count(), hatching.chunks().len()), (65, 2), "a full chunk and one more");
    assert_eq!(layer("Empty").path_count(), 0);
    let codes = layer("Codes");
    let colors: BTreeSet<(u8, bool)> = codes.paths().flat_map(|(_, p)| p.style.entries.iter()).filter_map(|e| match e {
        PaintEntry::Fill(Fill { paint: Paint::Color { color, .. }, .. }) => Some((color.space as u8, color.linear_rgb.is_some())), _ => None }).collect();
    assert_eq!(colors.len(), 8, "every color space in both forms");
    let anchors: Vec<Anchor> = codes.paths().flat_map(|(_, p)| p.geometry.subpaths()[0].to_vec()).collect();
    assert!(anchors.iter().any(|a| a.kind == AnchorKind::SYMMETRIC && a.in_handle() == a.out_handle().map(|v| -v) && a.out_handle() != [0.; 2]), "a symmetric anchor with an implied in-handle");
    assert!(anchors.iter().any(|a| a.kind == AnchorKind::SYMMETRIC && a.out_handle() == [0.; 2] && a.in_handle() != [0.; 2]), "a symmetric anchor with an explicit in-handle");
    assert!(codes.paths().any(|(_, p)| p.unknown.as_ref().is_some_and(|u| u.iter().any(|p| p.tag >> 2 & 3 == ValueClass::Items as u64))), "an Items-class unknown property");
    assert_eq!((codes.next_item(), codes.paths().map(|(_, p)| p.id.0).max()), (15, Some(10)), "the next item stays past deleted identities");
    let manifest = |bytes: &[u8]| -> serde_json::Value {
        let directory = super::archive::Directory::read(&mut std::io::Cursor::new(bytes), 16, 1 << 20).unwrap();
        serde_json::from_slice(&directory.read_member(&mut std::io::Cursor::new(bytes), directory.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap()
    };
    let resources = manifest(&bytes)["resources"].as_array().unwrap().clone();
    assert!(resources.iter().any(|r| r["type"] == "capy.vector-items/1" && r["encoding"] == "capy.vector-records/1"), "a raw chunk");
    assert!(resources.iter().any(|r| r["type"] == "capy.vector-items/1" && r["encoding"] == "capy.lz4-bytes/1"), "a compressed chunk");
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let capture = editor.capture(0, Default::default()).unwrap();
    let mut saved = Vec::new();
    super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut saved, &cancel).unwrap();
    assert!(saved == bytes, "a save without edits reproduces the fixture byte for byte");
}

#[test]
fn seeded_edit_scripts_keep_unknown_data_by_its_rules_and_never_lower_the_next_item() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; state };
    let unknown = |number: u64, flags: u64| UnknownProperty { tag: tag_word(number, flags, ValueClass::Data), value: Arc::from(&number.to_le_bytes()[..]) };
    let decorated = |id: u64| {
        let Record::Path(mut path) = line(id, &[[id as f64, 0.], [id as f64 + 9., 20.]], 2.) else { unreachable!() };
        path.unknown = Some(Arc::from(vec![unknown(900, IGNORABLE | COPY_SAFE), unknown(901, IGNORABLE)]));
        if let PaintEntry::Stroke(stroke) = &mut Arc::make_mut(&mut path.style).entries[0] { stroke.unknown = Some(Arc::from(vec![unknown(902, IGNORABLE | COPY_SAFE)])); }
        Record::Path(path)
    };
    let mut object = VectorObject::from_records((1..=150).map(decorated).collect());
    let mut history = vec![object.clone()];
    let pick = |object: &VectorObject, at: u64| object.paths().nth(at as usize % object.path_count().max(1)).map(|(_, p)| p.id);
    for _ in 0..400 {
        let before = object.clone();
        let step = next() % 7;
        object = match step {
            0 => {
                let ids: BTreeSet<ItemId> = (0..1 + next() % 5).filter_map(|_| pick(&object, next())).collect();
                let moved = object.transform_items(&ids, Affine64([1., 0., 0., 1., (next() % 40) as f64, 3.]), true).unwrap();
                for id in &ids {
                    let path = moved.record(moved.find(*id).unwrap()).unwrap().path().unwrap();
                    assert!(path.unknown.iter().flat_map(|u| u.iter()).all(|p| p.tag & COPY_SAFE != 0), "moving drops data that is not copy-safe");
                    assert!(path.unknown.iter().flat_map(|u| u.iter()).any(|p| p.tag & COPY_SAFE != 0), "and keeps copy-safe data");
                }
                moved
            }
            1 | 2 => {
                let Some(id) = pick(&object, next()) else { continue };
                let at = object.find(id).unwrap();
                let path = object.record(at).unwrap().path().unwrap().clone();
                let edited = if step == 1 { PathItem { name: Some(format!("n{}", next() % 100).into()), ..path.clone() } } else { path.with_style(Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: color(0.7), unknown: None })]))) };
                let copy_safe: Vec<_> = path.unknown.iter().flat_map(|u| u.iter()).filter(|p| p.tag & COPY_SAFE != 0).cloned().collect();
                let kept: Vec<_> = edited.unknown.iter().flat_map(|u| u.iter()).cloned().collect();
                if step == 1 { assert_eq!(edited.unknown, path.unknown, "renaming keeps every property"); } else { assert_eq!(kept, copy_safe, "restyling keeps copy-safe properties"); }
                object.replace([(at, Some(Record::Path(edited)))])
            }
            3 => match pick(&object, next()) { Some(id) => object.replace([(object.find(id).unwrap(), None)]), None => continue },
            4 => {
                let id = object.allocate_id();
                assert!(object.paths().all(|(_, p)| p.id < id), "a new path follows every identity in its object");
                object.insert_front(vec![decorated(id.0)])
            }
            5 if history.len() > 1 => { history.pop(); history.last().unwrap().clone() }
            _ => continue,
        };
        if step != 5 { history.push(before.clone()); history.push(object.clone()); history.swap_remove(history.len() - 2); }
        if step != 5 { assert!(object.next_item() >= before.next_item(), "edits never lower the next item"); }
        object.validate().unwrap();
        let encoded: Vec<(Vec<u8>, usize)> = object.chunks().iter().map(|c| (encode_chunk(c), c.records().len())).collect();
        let decoded = decode_object(&encoded.iter().map(|(b, n)| (&b[..], *n)).collect::<Vec<_>>(), &mut Reading::default()).unwrap();
        assert!(decoded.iter().zip(object.chunks()).all(|(a, b)| a.records() == b.records()) && decoded.len() == object.chunks().len(), "every state round-trips exactly");
    }
}

#[test]
fn arranging_paths_moves_them_in_stacking_order_and_rewrites_only_their_chunks() {
    let object = VectorObject::from_records((1..=200).map(|i| Record::Path(plain_line(i, [i as f64, 0.], [i as f64, 9.], 1.))).collect());
    let order = |object: &VectorObject| object.paths().map(|(_, p)| p.id.0).collect::<Vec<_>>();
    let ids = |list: &[u64]| list.iter().copied().map(ItemId).collect::<BTreeSet<_>>();
    let same = |a: &VectorObject, b: &VectorObject| a.chunks().iter().zip(b.chunks()).filter(|(x, y)| Arc::ptr_eq(x.storage(), y.storage())).count();

    let front = object.arrange(&ids(&[150, 5]), Arrange::Front);
    assert_eq!(order(&front)[..3], [5, 150, 1], "selected paths keep their relative order at the front");
    assert_eq!(order(&front).len(), 200);
    assert!(front.arrange(&ids(&[150, 5]), Arrange::Front).same_root(&front), "already in front is unchanged");
    let back = object.arrange(&ids(&[150, 5]), Arrange::Back);
    assert_eq!(order(&back)[197..], [200, 5, 150]);
    assert!(back.arrange(&ids(&[150, 5]), Arrange::Back).same_root(&back));

    let forward = object.arrange(&ids(&[10, 11, 70]), Arrange::Forward);
    assert_eq!(order(&forward)[7..12], [8, 10, 11, 9, 12], "a run moves past one path");
    assert_eq!(order(&forward)[67..71], [68, 70, 69, 71]);
    assert!(same(&object, &forward) >= object.chunks().len() - 3, "only the touched chunks change");
    let backward = object.arrange(&ids(&[64, 65, 200]), Arrange::Backward);
    assert_eq!(order(&backward)[62..67], [63, 66, 64, 65, 67], "a run crossing a chunk boundary moves together");
    assert_eq!(order(&backward)[199], 200, "the last path cannot move further back");
    assert!(object.arrange(&ids(&[1]), Arrange::Forward).same_root(&object), "the front path cannot move further forward");

    let opaque = Record::Opaque(OpaqueRecord { kind: 999 << 4 | IGNORABLE, id: 900, properties: Arc::from([]) });
    let walled = VectorObject::from_records(vec![Record::Path(plain_line(1, [0., 0.], [1., 1.], 1.)), opaque, Record::Path(plain_line(2, [0., 0.], [1., 1.], 1.))]);
    assert!(walled.arrange(&ids(&[2]), Arrange::Forward).same_root(&walled), "unknown records are not stepped over");
    assert_eq!(order(&walled.arrange(&ids(&[2]), Arrange::Front)), [2, 1]);
    walled.arrange(&ids(&[2]), Arrange::Front).validate().unwrap();
}

fn ink(id: u64, anchors: Vec<Anchor>, closed: bool, profile: Option<WidthProfile>) -> PathItem {
    let mut stroke = Stroke::new(color(0.2), 8.);
    (stroke.cap, stroke.join, stroke.profile) = (Cap::Round, Join::Round, profile.map(Arc::new));
    PathItem::new(ItemId(id), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, closed)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)])))
}
fn samples(path: &PathItem) -> Vec<([f64; 2], [f64; 2])> {
    let profile = path.style.strokes().next().unwrap().profile.clone();
    let mut out = Vec::new();
    let mut base = 0u32;
    for subpath in path.geometry.subpaths() {
        for (i, segment) in subpath.segments().enumerate() {
            for k in 0..=200 { let t = f64::from(k) / 200.; out.push((segment.point(t), profile.as_ref().map_or([1.; 2], |p| p.at(base + i as u32, t)))); }
        }
        base += subpath.segment_count() as u32;
    }
    out
}

#[test]
fn erasing_cuts_visible_ink_into_pieces_that_keep_their_shape_and_widths() {
    let curve = vec![
        Anchor::new([0., 0.], [0.; 2], [30., -40.], AnchorKind::CORNER),
        Anchor::new([100., 0.], [-30., -30.], [30., 30.], AnchorKind::SYMMETRIC),
        Anchor::new([200., 40.], [-20., 0.], [0.; 2], AnchorKind::CORNER),
    ];
    let profile = WidthProfile::new(vec![WidthKnot::new(0, 0., 0.1, 0.2), WidthKnot::new(0, 0.7, 1., 0.8), WidthKnot::new(1, 0.4, 0.5, 1.), WidthKnot::new(1, 1., 0.2, 0.1)]).unwrap();
    let path = ink(1, curve, false, Some(profile));
    let original = samples(&path);
    let eraser = Eraser { from: [100., -40.], to: [100., 40.], radius: 6. };
    let pieces = path.erased(&eraser, None).expect("the eraser crosses the path");
    assert_eq!(pieces.len(), 2, "one crossing leaves two pieces");
    for piece in &pieces {
        piece.validate().unwrap();
        for (point, width) in samples(piece) {
            let (nearest, expected) = original.iter().min_by(|a, b| { let d = |q: &[f64; 2]| (q[0] - point[0]).hypot(q[1] - point[1]); d(&a.0).total_cmp(&d(&b.0)) }).unwrap();
            assert!((nearest[0] - point[0]).hypot(nearest[1] - point[1]) < 0.5, "piece points lie on the original curve");
            assert!((width[0] - expected[0]).abs() < 0.02 && (width[1] - expected[1]).abs() < 0.02, "widths follow the original profile: {width:?} vs {expected:?}");
            assert!(eraser.from[0] - point[0] >= 6. - 1e-3 || point[0] - eraser.from[0] >= 6. - 1e-3, "nothing inside the eraser remains");
        }
    }
    assert!(path.erased(&Eraser { from: [400., 0.], to: [400., 10.], radius: 6. }, None).is_none(), "a miss leaves the path alone");
    assert_eq!(path.erased(&Eraser { from: [-10., 0.], to: [210., 20.], radius: 80. }, None), Some(Vec::new()), "covering everything removes the path");

    let square = ink(2, [[0., 0.], [50., 0.], [50., 50.], [0., 50.]].map(Anchor::corner).to_vec(), true, None);
    let opened = square.erased(&Eraser { from: [25., -5.], to: [25., 5.], radius: 3. }, None).unwrap();
    assert_eq!(opened.len(), 1, "cutting a closed path once opens it");
    let subpath = &opened[0].geometry.subpaths()[0];
    assert!(!subpath.closed);
    assert_eq!(subpath.len(), 6, "the open piece runs from the cut through every corner back to the cut");
    assert!((subpath.anchor(0).point()[0] - 32.).abs() < 1e-3 && (subpath.anchor(5).point()[0] - 18.).abs() < 1e-3);
    assert!(!opened[0].hit([25., 0.], 0.), "round caps leave the erased area clear");

    let compound = PathItem::new(ItemId(3), Arc::new(PathGeometry::new(vec![
        Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([100., 0.])], false),
        Subpath::new(&[Anchor::corner([0., 50.]), Anchor::corner([100., 50.])], false),
    ]).unwrap()), square.style.clone());
    let cut = compound.erased(&Eraser { from: [50., -5.], to: [50., 5.], radius: 3. }, None).unwrap();
    assert_eq!(cut.len(), 1, "a compound path stays one path");
    assert_eq!(cut[0].geometry.subpaths().len(), 3);
}

#[test]
fn erasing_a_layer_splits_or_removes_only_touched_paths_with_fresh_ids() {
    let object = VectorObject::from_records((1..=100).map(|i| Record::Path(plain_line(i, [0., i as f64 * 10.], [200., i as f64 * 10.], 2.))).collect());
    let mut index = VectorIndex::default();
    let eraser = Eraser { from: [100., 5.], to: [100., 52.], radius: 4. };
    let split = object.erase(&mut index, &eraser, EraseMode::Touched).unwrap();
    split.validate().unwrap();
    assert_eq!(split.path_count(), 105, "five crossed lines split in two");
    let order: Vec<u64> = split.paths().map(|(_, p)| p.id.0).take(11).collect();
    assert_eq!(order[..2], [1, order[1]], "a split keeps the first piece's identity in place");
    assert!(order[1] > 100, "the second piece gets a new identity");
    let whole = object.erase(&mut index, &eraser, EraseMode::Whole).unwrap();
    assert_eq!(whole.path_count(), 95, "Whole Path removes every touched path");
    assert!(object.erase(&mut index, &Eraser { from: [505., 505.], to: [505., 505.], radius: 5. }, EraseMode::Touched).is_none());
}

fn preserved_vector_layer(image: &crate::Image, bytes: &[u8], records: u64) -> crate::Editor {
    let mut object = crate::ImageObject::new(image.clone());
    object.affine = crate::authored::Affine64([1., 0., 0., 1., 40., 30.]);
    object.vector = Some(crate::authored::PreservedVector(Arc::from([(serde_json::json!({"records": records}), crate::authored::Resource::new(Arc::<[u8]>::from(bytes)))]), Arc::default(), Some(records + 7)));
    let mut editor = crate::Editor::new(crate::Document::from_artwork(crate::Artwork::new([200, 150]).unwrap()).unwrap());
    let (_, edit) = editor.document().create_object_layer_edit("Newer", object, None, 0).unwrap();
    editor.perform(edit).unwrap();
    editor
}

#[test]
fn newer_vector_layers_open_from_their_fallback_locked_and_save_back_unchanged() {
    let image: crate::Image = crate::color::source::rgba8_source([32, 24], |x, y| [x as u8 * 8, y as u8 * 10, 90, 255]).into();
    let unknown = record_bytes(900 << 4, 7, &[(1 << 5, vec![1, 2, 3])]);
    let readable = encode_chunk(&chunk(vec![line(3, &[[0., 0.], [10., 10.]], 2.)]));
    let saved = save(&preserved_vector_layer(&image, &unknown, 1));
    let reopened = open(saved.clone());
    assert!(reopened.vectors.is_empty(), "this reader cannot read the paths");
    let (_, _, object) = reopened.objects.iter().next().expect("the layer shows its fallback image");
    assert_eq!((object.image.extent, object.affine.0[4]), ([32, 24], 40.));
    let preserved = object.vector.as_ref().expect("the unreadable paths are kept");
    assert_eq!(preserved.0.len(), 1);
    assert_eq!(&**preserved.0[0].1.storage(), &unknown[..], "item records keep their bytes");
    let document = crate::Document::from_artwork(reopened.clone()).unwrap();
    let occurrence = *document.scene().order().iter().find(|h| document.scene().object_layer(**h).is_some()).unwrap();
    assert!(document.is_locked(occurrence), "a layer from a newer version cannot be edited");
    let again = open(save(&crate::Editor::new(document)));
    assert_eq!(&**again.objects.iter().next().unwrap().2.vector.as_ref().unwrap().0[0].1.storage(), &unknown[..], "saving keeps the paths for the newer version");

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let editor = crate::Editor::new(crate::Document::from_artwork(open(saved)).unwrap());
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = super::session_store::tests::SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let loaded = session.load().unwrap();
    let restored = loaded.editor.document().artwork.objects.iter().next().unwrap().2;
    assert_eq!(&**restored.vector.as_ref().unwrap().0[0].1.storage(), &unknown[..], "sessions keep the paths too");

    let current = open(save(&preserved_vector_layer(&image, &readable, 1)));
    assert!(current.objects.is_empty() && vector(&current).path_count() == 1, "a reader that knows every record opens the paths and drops the fallback");
}

#[test]
fn required_ink_on_stroke_preserves_locked_picture_and_paths() {
    let image: crate::Image = crate::color::source::rgba8_source([32, 24], |x, y| [x as u8 * 8, y as u8 * 10, 90, 255]).into();
    let with_stroke_unknown = |tag: u64, value: Vec<u8>| {
        let Record::Path(mut path) = line(3, &[[0., 0.], [10., 10.]], 2.) else { unreachable!() };
        let mut entries = path.style.entries.to_vec();
        let PaintEntry::Stroke(stroke) = &mut entries[0] else { unreachable!() };
        assert!(stroke.ink_profile.is_none());
        stroke.unknown = Some(Arc::from([UnknownProperty { tag, value: value.into() }]));
        path.style = Arc::new(Style::new(entries));
        encode_chunk(&chunk(vec![Record::Path(path)]))
    };
    let mut ink_payload = Vec::new();
    put_varuint(&mut ink_payload, 2);
    for values in [[0.0f32, 1.0, 0.0, 0.0, 1.0, 1.0], [1.0f32, 0.0, 0.0, 1.0, 0.5, 0.0]] {
        put_varuint(&mut ink_payload, 0);
        for v in values { ink_payload.extend_from_slice(&v.to_le_bytes()); }
    }
    assert_eq!(ink_payload.len(), 51);
    let ink_bytes = with_stroke_unknown(tag_word(28, 0, ValueClass::Data), ink_payload.clone());
    let future_bytes = with_stroke_unknown(tag_word(904, 0, ValueClass::Data), vec![1, 2, 3]);
    let expected_affine = crate::authored::Affine64([1., 0., 0., 1., 40., 30.]);
    let cancel = std::sync::atomic::AtomicBool::new(false);

    let mut reading = Reading::default();
    let decoded_ink = decode_chunk(&ink_bytes, 1, &mut reading).unwrap();
    assert!(reading.uses_new_vocab);
    assert_eq!(encode_chunk(&decoded_ink), ink_bytes);
    let Record::Path(decoded_path) = &decoded_ink.records()[0] else { unreachable!() };
    let decoded_stops = decoded_path.style.strokes().next().unwrap().ink_profile.as_deref().unwrap().stops();
    assert_eq!(decoded_stops, &[
        InkStop { segment: 0, t: 0.0, rgba: [1.0, 0.0, 0.0, 1.0], flow: 1.0 },
        InkStop { segment: 0, t: 1.0, rgba: [0.0, 0.0, 1.0, 0.5], flow: 0.0 },
    ]);
    let check_editable = |document: &crate::Document| {
        assert!(document.artwork.objects.is_empty());
        let vo = vector(&document.artwork);
        assert!(vo.uses_newer_required() && vo.needs_fallback());
        assert_eq!(vo.chunks().len(), 1);
        assert_eq!(encode_chunk(&vo.chunks()[0]), ink_bytes);
    };
    let saved_ink = save(&preserved_vector_layer(&image, &ink_bytes, 1));
    let doc_ink = crate::Document::from_artwork(open(saved_ink.clone())).unwrap();
    check_editable(&doc_ink);
    let again_ink = crate::Document::from_artwork(open(save(&crate::Editor::new(doc_ink)))).unwrap();
    check_editable(&again_ink);
    let editor_ink = crate::Editor::new(crate::Document::from_artwork(open(saved_ink)).unwrap());
    let cap_ink = editor_ink.capture_session(editor_ink.capture(1, Default::default()).unwrap()).unwrap();
    let sess_ink = super::session_store::tests::SavedSession::new(&cap_ink, serde_json::json!({}), &cancel).unwrap();
    check_editable(sess_ink.load().unwrap().editor.document());
    let transfer_ink = super::transfer::PreparedTransfer::capture(&editor_ink.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let desc_ink = serde_json::from_slice(&serde_json::to_vec(transfer_ink.descriptor()).unwrap()).unwrap();
    let chunks_ink = (0..transfer_ink.payload_count()).map(|i| vec![Arc::from(transfer_ink.read_chunk(i, 0, transfer_ink.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted_ink = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(desc_ink, chunks_ink)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    check_editable(&crate::Document::from_artwork((*adopted_ink.artwork).clone()).unwrap());

    assert!(is_unsupported(decode_chunk(&future_bytes, 1, &mut Reading::default())));
    let check_preserved = |document: &crate::Document| {
        assert!(document.artwork.vectors.is_empty());
        let (_, _, object) = document.artwork.objects.iter().next().expect("fallback picture opens");
        assert_eq!((object.image.extent, object.affine), ([32, 24], expected_affine));
        let preserved = object.vector.as_ref().expect("paths stay preserved");
        assert_eq!(preserved.0.len(), 1);
        assert_eq!(&**preserved.0[0].1.storage(), &future_bytes[..]);
        let occurrence = *document.scene().order().iter().find(|h| document.scene().object_layer(**h).is_some()).unwrap();
        assert!(document.is_locked(occurrence));
    };
    let saved = save(&preserved_vector_layer(&image, &future_bytes, 1));
    let document = crate::Document::from_artwork(open(saved.clone())).unwrap();
    check_preserved(&document);
    let again = crate::Document::from_artwork(open(save(&crate::Editor::new(document)))).unwrap();
    check_preserved(&again);
    let editor = crate::Editor::new(crate::Document::from_artwork(open(saved)).unwrap());
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = super::session_store::tests::SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let restored = session.load().unwrap();
    check_preserved(restored.editor.document());

    let plain_record = Record::Path(plain_line(1, [0., 0.], [10., 10.], 2.));
    let width_record = line(3, &[[0., 0.], [10., 10.]], 2.);
    assert!(!VectorObject::from_records(vec![plain_record.clone()]).uses_newer_required());
    assert!(!VectorObject::from_records(vec![plain_record.clone()]).needs_fallback());
    assert!(!VectorObject::from_records(vec![width_record.clone()]).uses_newer_required());
    assert!(!VectorObject::from_records(vec![width_record.clone()]).needs_fallback());
    let plain_bytes = encode_chunk(&chunk(vec![plain_record]));
    let width_bytes = encode_chunk(&chunk(vec![width_record]));
    assert_eq!(plain_bytes, [16, 1, 50, 32, 11, 1, 2, 0, 0, 0, 0, 0, 128, 40, 128, 40, 108, 35, 48, 0, 32, 236, 1, 24, 64, 0, 21, 160, 3, 18, 0, 0, 205, 204, 204, 61, 0, 0, 128, 62, 0, 0, 0, 63, 0, 0, 128, 63, 128, 2, 2, 128, 4]);
    assert_eq!(width_bytes, [16, 3, 104, 32, 27, 1, 2, 0, 7, 0, 0, 255, 3, 128, 2, 128, 4, 255, 1, 7, 128, 40, 128, 40, 255, 3, 128, 2, 128, 4, 255, 1, 108, 73, 48, 0, 70, 236, 1, 24, 64, 0, 21, 160, 3, 18, 0, 0, 205, 204, 204, 61, 0, 0, 128, 62, 0, 0, 0, 63, 0, 0, 128, 63, 128, 2, 2, 128, 4, 160, 2, 1, 1, 192, 2, 1, 1, 128, 3, 27, 3, 0, 5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 63, 0, 0, 128, 63, 0, 0, 0, 63, 0, 6, 205, 204, 76, 62]);
}

#[test]
fn ink_profile_wire_framing_validation_and_roundtrip() {
    use crate::color::RgbSpace;
    let stop_bytes = |stops: &[(u64, [f32; 6])]| {
        let mut out = Vec::new();
        put_varuint(&mut out, stops.len() as u64);
        for &(delta, vals) in stops {
            put_varuint(&mut out, delta);
            for v in vals { out.extend_from_slice(&v.to_le_bytes()); }
        }
        out
    };
    let good_val = stop_bytes(&[
        (0, [0.0, 0.9, 0.1, 0.1, 1.0, 1.0]),
        (0, [1.0, 0.1, 0.1, 0.9, 0.5, 0.25]),
    ]);
    assert_eq!(good_val.len(), 51);
    let mut framed = Vec::new();
    put_varuint(&mut framed, INK_PROFILE);
    put_varuint(&mut framed, good_val.len() as u64);
    framed.extend_from_slice(&good_val);
    assert_eq!(framed.len(), 54);

    let path_with_stroke_tag = |tag: u64, value: Vec<u8>, segs: usize, gradient: bool| {
        let anchors: Vec<_> = (0..=segs).map(|i| Anchor::corner([i as f64 * 10., 0.])).collect();
        let geo = Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap());
        let paint = if gradient {
            Paint::Gradient {
                gradient: Arc::new(crate::authored::text::Gradient {
                    kind: crate::authored::text::GradientKind::Linear { start: [0., 0.], end: [1., 0.] },
                    box_mode: crate::authored::text::GradientBox::Item,
                    spread: crate::authored::text::GradientSpread::Pad,
                    mix: crate::authored::text::GradientMix::Srgb,
                    transform: Affine64::default(),
                    stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
                }),
                unknown: None,
            }
        } else {
            Paint::color(RgbColor::new(RgbSpace::Srgb, [0.2, 0.8, 0.2, 1.0]).unwrap())
        };
        let mut st = Stroke::new(paint, 2.0);
        st.unknown = Some(Arc::from([UnknownProperty { tag, value: value.into() }]));
        encode_chunk(&chunk(vec![Record::Path(PathItem::new(ItemId(1), geo, Arc::new(Style::new(vec![PaintEntry::Stroke(st)]))))]))
    };

    for cut in 0..good_val.len() {
        assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, good_val[..cut].to_vec(), 1, false), 1, &mut Reading::default())), "cut={cut}");
    }
    let mut trailing = good_val.clone();
    trailing.push(0);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, trailing, 1, false), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, vec![0], 1, false), 1, &mut Reading::default())));
    let mut too_many = good_val.clone();
    too_many[0] = 3;
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, too_many, 1, false), 1, &mut Reading::default())));
    let mut max_cnt = Vec::new();
    put_varuint(&mut max_cnt, u64::MAX);
    max_cnt.extend_from_slice(&good_val[1..]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, max_cnt, 1, false), 1, &mut Reading::default())));
    let mut overlong_cnt = vec![0x82, 0x00];
    overlong_cnt.extend_from_slice(&good_val[1..]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, overlong_cnt, 1, false), 1, &mut Reading::default())));
    let mut overlong_delta = vec![2, 0x80, 0x00];
    overlong_delta.extend_from_slice(&good_val[2..]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, overlong_delta, 1, false), 1, &mut Reading::default())));

    let big_delta = stop_bytes(&[(u64::from(u32::MAX) + 1, [0.0, 1.0, 0.0, 0.0, 1.0, 1.0])]);
    assert!(is_unsupported(decode_chunk(&path_with_stroke_tag(INK_PROFILE, big_delta, 2, false), 1, &mut Reading::default())));
    let sum_overflow = stop_bytes(&[
        (u64::from(u32::MAX), [0.0, 1.0, 0.0, 0.0, 1.0, 1.0]),
        (1, [1.0, 0.0, 0.0, 1.0, 1.0, 1.0]),
    ]);
    assert!(is_unsupported(decode_chunk(&path_with_stroke_tag(INK_PROFILE, sum_overflow, 2, false), 1, &mut Reading::default())));

    let reordered = stop_bytes(&[
        (0, [0.8, 1.0, 0.0, 0.0, 1.0, 1.0]),
        (0, [0.2, 0.0, 0.0, 1.0, 1.0, 1.0]),
    ]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, reordered, 1, false), 1, &mut Reading::default())));
    let dup = stop_bytes(&[
        (0, [0.5, 1.0, 0.0, 0.0, 1.0, 1.0]),
        (0, [0.5, 0.0, 0.0, 1.0, 1.0, 1.0]),
    ]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, dup, 1, false), 1, &mut Reading::default())));

    for altered in [
        tag_word(28, IGNORABLE, ValueClass::Data),
        tag_word(28, COPY_SAFE, ValueClass::Data),
        tag_word(28, 0, ValueClass::Nested),
        tag_word(28, 16, ValueClass::Data),
    ] {
        assert!(is_invalid(decode_chunk(&path_with_stroke_tag(altered, good_val.clone(), 1, false), 1, &mut Reading::default())), "altered={altered}");
    }

    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, good_val.clone(), 1, true), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, good_val.clone(), 0, false), 1, &mut Reading::default())));
    let oob_seg = stop_bytes(&[(1, [0.0, 1.0, 0.0, 0.0, 1.0, 1.0])]);
    assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, oob_seg, 1, false), 1, &mut Reading::default())));

    for bad_idx in 0..6 {
        let mut vals = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
        vals[bad_idx] = f32::NAN;
        assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, stop_bytes(&[(0, vals)]), 1, false), 1, &mut Reading::default())));
        vals[bad_idx] = f32::INFINITY;
        assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, stop_bytes(&[(0, vals)]), 1, false), 1, &mut Reading::default())));
    }
    for (idx, v) in [(0, -0.01), (0, 1.01), (4, -0.01), (4, 1.01), (5, -0.01), (5, 1.01)] {
        let mut vals = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
        vals[idx] = v;
        assert!(is_invalid(decode_chunk(&path_with_stroke_tag(INK_PROFILE, stop_bytes(&[(0, vals)]), 1, false), 1, &mut Reading::default())));
    }

    let on_path = record_bytes(PATH, 1, &[(GEOMETRY, geometry_bytes()), (INK_PROFILE, good_val.clone())]);
    assert!(is_unsupported(decode_chunk(&on_path, 1, &mut Reading::default())));
    let mut fill_path = plain_line(1, [0., 0.], [10., 0.], 2.);
    fill_path.style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
        paint: Paint::color(RgbColor::BLACK),
        unknown: Some(Arc::from([UnknownProperty { tag: INK_PROFILE, value: good_val.clone().into() }])),
    })]));
    assert!(is_unsupported(decode_chunk(&encode_chunk(&chunk(vec![Record::Path(fill_path)])), 1, &mut Reading::default())));
    let mut stroke_only = Stroke::new(Paint::color(RgbColor::BLACK), 2.);
    stroke_only.ink_profile = Some(Arc::new(InkProfile::new(vec![
        InkStop { segment: 0, t: 0., rgba: [1., 0., 0., 1.], flow: 1. },
        InkStop { segment: 0, t: 1., rgba: [0., 0., 1., 1.], flow: 0.5 },
    ]).unwrap()));
    for ctx in [PaintStreamContext::TextSteps, PaintStreamContext::GroupSteps, PaintStreamContext::StoryCharPaint, PaintStreamContext::TreatmentPaints, PaintStreamContext::ResultPaint] {
        let mut st = crate::authored::text::CheckState::default();
        assert!(decode_paint_stream(&encode_style(&Style::new(vec![PaintEntry::Stroke(stroke_only.clone())])), 0, ctx, 0, &mut st).is_err(), "ctx={ctx:?}");
    }

    let uniform_val = stop_bytes(&[
        (0, [-0.0, 0.9, 0.1, 0.1, 1.0, 1.0]),
        (0, [1.0, 0.9, 0.1, 0.1, 1.0, 1.0]),
    ]);
    let uniform_bytes = path_with_stroke_tag(INK_PROFILE, uniform_val, 1, false);
    let uniform_dec = decode_chunk(&uniform_bytes, 1, &mut Reading::default()).unwrap();
    let Record::Path(up) = &uniform_dec.records()[0] else { unreachable!() };
    let ust = up.style.strokes().next().unwrap();
    assert_eq!(ust.paint.rgb().unwrap(), RgbColor::new(RgbSpace::Srgb, [0.2, 0.8, 0.2, 1.0]).unwrap());
    let uip = ust.ink_profile.as_deref().unwrap();
    assert_eq!(uip.stops().len(), 2);
    assert_eq!(uip.stops()[0].t.to_bits(), 0.0f32.to_bits());
    assert_eq!(uip.stops()[0].rgba, [0.9, 0.1, 0.1, 1.0]);
    assert!(record_properties_fit(&Record::Path(up.clone())));

    let huge_stops = (0..(MAX_PROPERTY_BYTES / 25 + 1)).map(|i| InkStop { segment: i as u32, t: 0., rgba: [0.; 4], flow: 1. }).collect();
    assert!(InkProfile::new(huge_stops).is_err());

    let geo = Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([10., 15.]), Anchor::corner([60., 15.])], false)]).unwrap());
    let mut marked_stroke = Stroke::new(Paint::color(RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.1, 1.0]).unwrap()), 6.0);
    marked_stroke.set_ink(vec![
        InkStop { segment: 0, t: 0.0, rgba: [0.9, 0.1, 0.1, 1.0], flow: 1.0 },
        InkStop { segment: 0, t: 1.0, rgba: [0.1, 0.1, 0.9, 0.8], flow: 0.4 },
    ], 1).unwrap();
    let marked_path = PathItem::new(ItemId(1), geo, Arc::new(Style::new(vec![PaintEntry::Stroke(marked_stroke)])));
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let bytes_anchor = encode_anchor(j, &None);
    let bytes_items = encode_chunk(&VectorChunk::new(vec![Record::Path(marked_path.clone())]));
    let mut old_obj = crate::authored::ImageObject::new(fallback_image([64, 26]));
    old_obj.affine = w.compose(j).canonical();
    old_obj.vector = Some(crate::authored::PreservedVector(
        Arc::from([
            (serde_json::json!({"records": 1}), crate::authored::Resource::new(Arc::from(bytes_anchor))),
            (serde_json::json!({"records": 1}), crate::authored::Resource::new(Arc::from(bytes_items))),
        ]),
        Arc::from([]),
        Some(2),
    ));
    let mut old_art = crate::Artwork::new([256, 192]).unwrap();
    let oh = old_art.objects.insert(crate::PortableId::random(), old_obj).unwrap();
    let occ = old_art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), "MarkedOld")).unwrap();
    let stack = old_art.compositions.get(old_art.root).unwrap().result;
    old_art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut old_ed = crate::Editor::new(crate::Document::from_artwork(old_art).unwrap());
    let plan = old_ed.document().canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 192], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    old_ed.perform(crate::Edit::Batch(plan.edits)).unwrap();
    let round_art = open(save(&old_ed));
    assert!(round_art.objects.is_empty());
    let round_vec = vector(&round_art);
    assert_eq!(round_vec.transform(), Affine64([-1., 0., 0., 1., 256., 0.]).compose(w).canonical());
    assert_eq!(round_vec.paths().next().unwrap().1, &marked_path);
}

#[test]
fn erasing_up_to_intersections_removes_the_touched_span_between_crossings() {
    let horizontal = plain_line(1, [0., 50.], [300., 50.], 2.);
    let left = plain_line(2, [100., 0.], [100., 100.], 2.);
    let right = plain_line(3, [200., 0.], [200., 100.], 2.);
    let object = VectorObject::from_records(vec![Record::Path(horizontal.clone()), Record::Path(left), Record::Path(right)]);
    let mut index = VectorIndex::default();
    let eraser = Eraser { from: [150., 45.], to: [150., 55.], radius: 3. };
    let erased = object.erase(&mut index, &eraser, EraseMode::ToIntersection).unwrap();
    erased.validate().unwrap();
    let pieces: Vec<[f64; 4]> = erased.paths().filter(|(_, p)| p.id == ItemId(1) || p.id.0 > 3).map(|(_, p)| p.geometry.hull()).collect();
    assert_eq!(pieces.len(), 2, "the line keeps both outer parts: {pieces:?}");
    assert!(pieces.iter().any(|h| (h[0] - 0.).abs() < 1e-3 && (h[2] - 100.).abs() < 1e-3), "{pieces:?}");
    assert!(pieces.iter().any(|h| (h[0] - 200.).abs() < 1e-3 && (h[2] - 300.).abs() < 1e-3), "{pieces:?}");
    assert_eq!(erased.paths().filter(|(_, p)| p.id == ItemId(2) || p.id == ItemId(3)).count(), 2, "the crossing lines stay");
    let cut = object.erase(&mut index, &eraser, EraseMode::Touched).unwrap();
    assert!(cut.paths().filter(|(_, p)| p.id == ItemId(1) || p.id.0 > 3).any(|(_, p)| p.geometry.hull()[2] > 140. && p.geometry.hull()[2] < 150.), "Touched Part cuts only under the eraser");
    let alone = VectorObject::from_records(vec![Record::Path(horizontal)]);
    let gone = alone.erase(&mut VectorIndex::default(), &eraser, EraseMode::ToIntersection).unwrap();
    assert_eq!(gone.path_count(), 0, "a line that crosses nothing goes entirely");
    let square = PathItem::new(ItemId(9), Arc::new(PathGeometry::new(vec![Subpath::new(&[[0., 0.], [40., 0.], [40., 40.], [0., 40.]].map(Anchor::corner), true)]).unwrap()), Arc::new(Style::default()));
    assert!(square.encloses([20., 20.], 0.1) && !square.encloses([60., 20.], 0.1), "a closed path encloses its inside");
    assert!(!plain_line(10, [0., 0.], [40., 40.], 2.).encloses([20., 10.], 0.1), "an open unfilled line encloses nothing");
}

#[test]
fn merging_a_plain_vector_layer_down_onto_another_keeps_paths() {
    let artwork = crate::Artwork::new([640, 480]).unwrap();
    let mut editor = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let (lower, edit) = editor.document().create_vector_layer_edit("Lines", VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 10.], [100., 10.], 2.))]), None, 0).unwrap();
    editor.perform(edit).unwrap();
    let (upper, edit) = editor.document().create_vector_layer_edit("More", VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 50.], [100., 50.], 2.)), Record::Path(plain_line(2, [10., 90.], [100., 90.], 2.))]), None, 0).unwrap();
    editor.perform(edit).unwrap();
    let mut moved = editor.document().scene().occurrence(upper).unwrap().clone();
    moved.offset = [5, 7];
    editor.perform(crate::Edit::Occurrence(crate::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(moved)).unwrap())).unwrap();
    let mut working = editor.document().working.clone();
    working.occurrence = Some(upper);
    editor.perform(crate::Edit::Working(working)).unwrap();
    assert!(editor.document().merge_rasterizes(crate::MergeKind::Down).is_empty());
    assert_eq!(editor.document().merge_rasterizes(crate::MergeKind::Visible).len(), 2, "Merge Visible turns both into pixels");
    let edits = editor.document().vector_merge_down().expect("two plain vector layers merge as paths");
    editor.perform(crate::Edit::Batch(edits)).unwrap();
    let document = editor.document();
    assert!(document.scene().occurrence(upper).is_none() && document.working.occurrence == Some(lower));
    let merged = document.scene().vector_layer(lower).unwrap();
    merged.validate().unwrap();
    assert_eq!(merged.path_count(), 3);
    let fronts: Vec<[f64; 2]> = merged.paths().map(|(_, p)| p.geometry.subpaths()[0].anchor(0).point()).collect();
    assert_eq!(fronts, [[15., 57.], [15., 97.], [10., 10.]], "the upper paths sit in front, at their place on the canvas");
    editor.undo().unwrap();
    assert!(editor.document().scene().vector_layer(upper).is_some(), "one undo step restores both layers");
    let mut faded = editor.document().scene().occurrence(upper).unwrap().clone();
    faded.opacity = 0.5;
    editor.perform(crate::Edit::Occurrence(crate::RecordChange::replace(&editor.document().artwork.occurrences, upper, Some(faded)).unwrap())).unwrap();
    assert!(editor.document().vector_merge_down().is_none(), "a faded layer bakes into pixels");
    assert_eq!(editor.document().merge_rasterizes(crate::MergeKind::Down), [upper, lower]);
}

#[test]
fn colors_caps_and_joins_use_fixed_wire_codes() {
    let mut entries = Vec::new();
    for (code, space) in [(0u8, crate::color::RgbSpace::Srgb), (1, crate::color::RgbSpace::DisplayP3), (2, crate::color::RgbSpace::AdobeRgb), (3, crate::color::RgbSpace::ProPhoto)] {
        for (form, color) in [(0u8, RgbColor::new(space, [0.5, 0.25, 0.125, 1.]).unwrap()), (1, RgbColor::from_linear(space, [1.5, 0.25, 0.125, 1.]).unwrap())] {
            entries.push((code, form, PaintEntry::Fill(Fill { paint: Paint::color(color), unknown: None })));
        }
    }
    for (code, (cap, join)) in [(1u8, (Cap::Round, Join::Round)), (2, (Cap::Square, Join::Bevel))] {
        let mut stroke = Stroke::new(color(0.5), 2.);
        (stroke.cap, stroke.join) = (cap, join);
        let bytes = encode_chunk(&chunk(vec![Record::Path(PathItem::new(ItemId(9), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0.; 2])], false)]).unwrap()), Arc::new(Style::new(vec![PaintEntry::Stroke(stroke)]))))]));
        for tag in [CAP, JOIN] {
            let mut property = Vec::new();
            put_varuint(&mut property, tag);
            property.extend([1, code]);
            assert!(bytes.windows(property.len()).any(|w| w == property));
        }
    }
    for (code, form, entry) in entries {
        let bytes = encode_chunk(&chunk(vec![Record::Path(PathItem::new(ItemId(9), Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0.; 2])], false)]).unwrap()), Arc::new(Style::new(vec![entry.clone()]))))]));
        let PaintEntry::Fill(Fill { paint: Paint::Color { color, .. }, .. }) = &entry else { unreachable!() };
        let form = if color.linear_rgb.is_some() { form } else { 0 };
        let mut property = Vec::new();
        put_varuint(&mut property, COLOR_VALUE);
        property.extend([18, code, form]);
        assert!(bytes.windows(property.len()).any(|w| w == property), "space {code} form {form}");
        let decoded = decode_chunk(&bytes, 1, &mut Reading::default()).unwrap();
        assert_eq!(decoded.records()[0].path().unwrap().style.entries[0], entry);
    }
}

#[test]
fn slot_values_name_existing_slots_and_stay_behind_when_paths_leave_their_object() {
    let slots = |value: Vec<u8>| record_bytes(PATH, 4, &[(GEOMETRY, geometry_bytes()), (tag_word(1000, IGNORABLE | COPY_SAFE, ValueClass::Slots), value)]);
    assert!(decode_chunk(&slots(vec![0, 1]), 1, &mut Reading::slots(2)).is_ok());
    assert!(is_invalid(decode_chunk(&slots(vec![0, 2]), 1, &mut Reading::slots(2))));
    assert!(is_invalid(decode_chunk(&slots(vec![0]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&slots(vec![0x80]), 1, &mut Reading::slots(2))));
    assert!(decode_chunk(&slots(Vec::new()), 1, &mut Reading::default()).is_ok());
    let nested = record_bytes(PATH, 4, &[(GEOMETRY, geometry_bytes()), (tag_word(1001, IGNORABLE, ValueClass::Nested), record_bytes(kind_word(60) | IGNORABLE, 0, &[(tag_word(1002, IGNORABLE, ValueClass::Slots), vec![1])]))]);
    assert!(decode_chunk(&nested, 1, &mut Reading::slots(2)).is_ok() && is_invalid(decode_chunk(&nested, 1, &mut Reading::slots(1))));

    let artwork = open(include_bytes!("codec/fixtures/vector-future.capy").to_vec());
    let object = vector(&artwork).clone();
    let Record::Path(path) = &object.records().next().unwrap().1 else { panic!() };
    assert!(path.unknown.as_ref().is_some_and(|u| u[0].tag >> 2 & 3 == ValueClass::Slots as u64));
    let mut kept = BTreeSet::new();
    kept.insert(path.id);
    let (_, same) = object.copies(&kept, &object).unwrap();
    let (_, other) = object.copies(&kept, &VectorObject::default()).unwrap();
    assert_eq!(same[0].path().unwrap().unknown, path.unknown);
    assert_eq!(other[0].path().unwrap().unknown, None, "slot references never point into another object's slots");
    let moved = object.transform_items(&kept, Affine64([1., 0., 0., 1., 5., 5.]), true).unwrap();
    assert!(Arc::ptr_eq(moved.slots(), object.slots()), "edits keep the object's slots");
}

#[test]
fn future_slots_open_editable_or_from_their_fallback_and_save_back_byte_for_byte() {
    let fixed = include_bytes!("codec/fixtures/vector-future.capy").to_vec();
    let artwork = open(fixed.clone());
    let object = vector(&artwork);
    assert_eq!(object.path_count(), 1);
    let [Slot::Image(texture), Slot::Resource(font)] = &object.slots()[..] else { panic!("an image and a resource slot") };
    assert_eq!(texture.extent, [16, 12]);
    assert_eq!((font.kind.as_ref(), font.length), ("example.font/1", 24));
    assert_eq!(&*font.read_chunk(0, 24, &std::sync::atomic::AtomicBool::new(false)).unwrap(), b"capy future font program");
    let (_, _, newer) = artwork.objects.iter().next().expect("the newer layer opens from its fallback");
    let preserved = newer.vector.as_ref().unwrap();
    assert!(matches!(&preserved.1[..], [Slot::Resource(a), Slot::Image(b)] if a.id == font.id && b.id() == texture.id()));
    assert!(super::artwork_records::slot_resources(&artwork).contains(&font.id));
    let document = crate::Document::from_artwork(artwork.clone()).unwrap();
    let newer_layer = *document.scene().order().iter().find(|h| document.scene().object_layer(**h).is_some()).unwrap();
    assert!(document.is_locked(newer_layer));
    let editor = crate::Editor::new(document);
    assert!(save(&editor) == fixed, "a save without edits reproduces the fixture byte for byte");

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = super::session_store::tests::SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let loaded = session.load().unwrap();
    let restored = &loaded.editor.document().artwork;
    assert!(matches!(&vector(restored).slots()[..], [Slot::Image(_), Slot::Resource(r)] if r.kind.as_ref() == "example.font/1"));
    assert!(restored.extensions.resources.is_empty());

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let mut receiver = pollster::block_on(super::transfer::TransferReceiver::new(descriptor, crate::ProjectLimits::default())).unwrap();
    for index in receiver.missing_payloads() {
        let length = transfer.payload_len(index).unwrap();
        let mut offset = 0;
        while offset < length {
            let count = (length - offset).min(super::MAX_RANGE_BYTES as u64) as usize;
            receiver.push_chunk(index, &transfer.read_chunk(index, offset, count).unwrap()).unwrap();
            offset += count as u64;
        }
    }
    let adopted = receiver.finish().unwrap().adopt_verified(crate::ProjectLimits::default(), &cancel).unwrap();
    assert!(matches!(&vector(&adopted.artwork).slots()[..], [Slot::Image(_), Slot::Resource(r)] if r.id == font.id));
    assert!(adopted.artwork.extensions.resources.is_empty(), "slot resources are not ancillary extensions");
    let mut edited = crate::Editor::new(crate::Document::from_artwork((*adopted.artwork).clone()).unwrap());
    let layer = *edited.document().scene().order().iter().find(|h| edited.document().scene().vector_layer(**h).is_some()).unwrap();
    let moved = vector(&edited.document().artwork).transformed(Affine64([1., 0., 0., 1., 3., 0.])).unwrap();
    edited.perform(edited.document().vector_object_edit(layer, moved).unwrap()).unwrap();
    let reopened = open(save(&edited));
    assert_eq!(vector(&reopened).slots().len(), 2);
    assert!(reopened.objects.iter().next().unwrap().2.vector.as_ref().is_some_and(|v| v.1.len() == 2));
}

#[test]
fn chunks_that_do_not_compress_are_stored_raw_and_reopen() {
    let mut state = 0x1234_5678_9abc_def1u64;
    let mut next = move || { state ^= state << 13; state ^= state >> 7; state ^= state << 17; (state >> 11) as f64 / (1u64 << 53) as f64 };
    let anchors: Vec<Anchor> = (0..2000).map(|_| Anchor::new([next() * 640., next() * 480.], [next() * 9. - 4.5, next() * 9. - 4.5], [next() * 9. - 4.5, next() * 9. - 4.5], AnchorKind::CORNER)).collect();
    let path = PathItem::new(ItemId(0x9f3a_5c21_77e4_0b6d), Arc::new(PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap()),
        Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 3.))])));
    let (mut editor, layer) = document_with_paths(1);
    editor.perform(editor.document().vector_object_edit(layer, VectorObject::from_records(vec![Record::Path(path.clone())])).unwrap()).unwrap();
    let saved = save(&editor);
    let directory = super::archive::Directory::read(&mut std::io::Cursor::new(&saved), 16, 1 << 20).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&directory.read_member(&mut std::io::Cursor::new(&saved), directory.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap();
    assert!(manifest["resources"].as_array().unwrap().iter().any(|r| r["type"] == "capy.vector-items/1" && r["encoding"] == "capy.vector-records/1"));
    let reopened = open(saved);
    assert_eq!(vector(&reopened).paths().next().unwrap().1, &path);
    let again = crate::Editor::new(crate::Document::from_artwork(reopened).unwrap());
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let capture = again.capture_session(again.capture(1, Default::default()).unwrap()).unwrap();
    let session = super::session_store::tests::SavedSession::new(&capture, serde_json::json!({}), &cancel).unwrap();
    let loaded = session.load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork).paths().next().unwrap().1, &path);
}

#[test]
fn opening_charges_the_records_that_decoded_vector_bytes_become() {
    let (editor, _) = document_with_paths(3000);
    let saved = save(&editor);
    let directory = super::archive::Directory::read(&mut std::io::Cursor::new(&saved), 16, 1 << 24).unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(&directory.read_member(&mut std::io::Cursor::new(&saved), directory.member("manifest.json").unwrap(), 1 << 24).unwrap()).unwrap();
    let decoded: u64 = manifest["resources"].as_array().unwrap().iter().filter(|r| r["type"] == "capy.vector-items/1")
        .map(|r| r["data"]["decoded_bytes"].as_str().map_or_else(|| r["bytes"].as_str().unwrap(), |v| v).parse::<u64>().unwrap()).sum();
    let resident = crate::history_budget::Accounting::default().charge_vector(vector(&open(saved.clone()))) as u64;
    assert!(resident > decoded, "records hold more than their wire bytes: {resident} vs {decoded}");
    let outcome = |budget: u64| {
        let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(saved.clone()))).unwrap();
        super::codec::open(backing, crate::ProjectLimits { raster_bytes: budget, asset_bytes: 0, ..Default::default() }, &std::sync::atomic::AtomicBool::new(false))
    };
    assert_eq!(outcome(decoded + resident / 2).unwrap_err(), crate::MEMORY_BUDGET_EXCEEDED);
    assert!(matches!(outcome(decoded + resident).unwrap(), super::codec::OpenOutcome::Candidate { .. }));
}

fn fallback_image(extent: [u32; 2]) -> crate::authored::Image {
    crate::authored::Image::new(crate::color::source::rgba8_source(extent, |x, y| [x as u8, y as u8, 200, 255]))
}

#[test]
fn k11_anchor_validation_rejects_malformed_and_preserves_unknown_properties() {
    let j = Affine64([2., 0., 0., 2., 12., -6.]);
    let keep = UnknownProperty { tag: tag_word(910, IGNORABLE | COPY_SAFE, ValueClass::Data), value: Arc::from([1u8, 2, 3]) };
    let drop_on_edit = UnknownProperty { tag: tag_word(911, IGNORABLE, ValueClass::Data), value: Arc::from([9u8]) };
    let k11_bytes = encode_anchor(j, &Some(Arc::from([keep.clone(), drop_on_edit.clone()])));
    let mut reading = Reading::default();
    let empty_chunk = decode_chunk(&k11_bytes, 1, &mut reading).unwrap();
    assert!(empty_chunk.records().is_empty());
    let anchor = reading.anchor.clone().expect("decoded anchor");
    assert_eq!(anchor.affine, j);
    assert_eq!(anchor.unknown.as_ref().unwrap().len(), 2);
    assert_eq!(encode_anchor(anchor.affine, &anchor.unknown), k11_bytes);

    let mut combined = k11_bytes.clone();
    combined.extend(encode_chunk(&chunk(vec![line(1, &[[0., 0.], [4., 4.]], 2.)])));
    let mut reading = Reading::default();
    let combined_chunk = decode_chunk(&combined, 2, &mut reading).unwrap();
    assert_eq!(combined_chunk.records().len(), 1);
    assert_eq!(reading.anchor.unwrap().affine, j);

    let mut data48 = Vec::new();
    for v in j.0 { data48.extend_from_slice(&v.to_le_bytes()); }
    assert!(is_invalid(decode_chunk(&record_bytes(ANCHOR, 1, &[(ANCHOR_AFFINE, data48.clone())]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(ANCHOR, 0, &[]), 1, &mut Reading::default())));
    assert!(is_invalid(decode_chunk(&record_bytes(ANCHOR, 0, &[(ANCHOR_AFFINE, vec![0; 40])]), 1, &mut Reading::default())));
    let mut nan_data = data48.clone();
    nan_data[..8].copy_from_slice(&f64::NAN.to_le_bytes());
    assert!(is_invalid(decode_chunk(&record_bytes(ANCHOR, 0, &[(ANCHOR_AFFINE, nan_data)]), 1, &mut Reading::default())));
    let mut singular = Vec::new();
    for v in [1.0f64, 0., 1., 0., 0., 0.] { singular.extend_from_slice(&v.to_le_bytes()); }
    assert!(is_invalid(decode_chunk(&record_bytes(ANCHOR, 0, &[(ANCHOR_AFFINE, singular)]), 1, &mut Reading::default())));
    assert!(decode_chunk(&record_bytes(ANCHOR | IGNORABLE, 0, &[(ANCHOR_AFFINE, data48.clone())]), 1, &mut Reading::default()).is_ok());
    assert!(is_unsupported(decode_chunk(&record_bytes(ANCHOR | KIND_PARENT, 0, &[(ANCHOR_AFFINE, data48.clone())]), 1, &mut Reading::default())));

    let mut second = encode_chunk(&chunk(vec![line(1, &[[0., 0.], [1., 1.]], 1.)]));
    second.extend(&k11_bytes);
    assert!(is_invalid(decode_chunk(&second, 2, &mut Reading::default())));
    let mut dup = k11_bytes.clone();
    dup.extend(&k11_bytes);
    assert!(is_invalid(decode_chunk(&dup, 2, &mut Reading::default())));
    assert!(matches!(decode_object(&[(&encode_chunk(&chunk(vec![line(1, &[[0., 0.], [1., 1.]], 1.)])), 1), (&k11_bytes, 1)], &mut Reading::default()), Err(DecodeError::Invalid(_))));
    assert!(is_unsupported(decode_chunk(&record_bytes(PATH, 1, &[(GEOMETRY, geometry_bytes()), (ANCHOR_AFFINE, data48.clone())]), 1, &mut Reading::default())));
    assert!(is_unsupported(decode_chunk(&record_bytes(ANCHOR, 0, &[(ANCHOR_AFFINE, data48), (tag_word(912, 0, ValueClass::Data), vec![1])]), 1, &mut Reading::default())));
}

#[test]
fn released_vocabulary_writes_no_k11_or_fallback_and_newer_required_requires_fallback() {
    let manifest_of = |bytes: &[u8]| -> serde_json::Value {
        let directory = super::archive::Directory::read(&mut std::io::Cursor::new(bytes), 16, 1 << 20).unwrap();
        serde_json::from_slice(&directory.read_member(&mut std::io::Cursor::new(bytes), directory.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap()
    };

    let parent = kind_word(60) | IGNORABLE | COPY_SAFE | KIND_PARENT;
    let ignorable_child = Record::Opaque(OpaqueRecord { kind: PATH, id: 2, properties: Arc::from([]) });
    let released = VectorObject::from_records(vec![
        line(1, &[[10., 10.], [30., 20.]], 2.),
        Record::Opaque(OpaqueRecord { kind: parent, id: 10, properties: Arc::from([]) }),
        ignorable_child,
        Record::End,
    ]);
    assert!(!released.uses_newer_required());
    assert!(!released.needs_fallback());
    let mut artwork = crate::Artwork::new([64, 64]).unwrap();
    let vh = artwork.vectors.insert(crate::PortableId::random(), released).unwrap();
    let occ = artwork.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Released")).unwrap();
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    artwork.stacks.get_mut(stack).unwrap().entries.push(occ);
    let editor = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let saved = save(&editor);
    let manifest = manifest_of(&saved);
    let vo = manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert!(vo["data"].get("fallback").is_none());

    let newer_item = Record::Opaque(OpaqueRecord { kind: kind_word(99), id: 5, properties: Arc::from([]) });
    let with_newer = VectorObject::from_records(vec![line(1, &[[10., 10.], [30., 20.]], 2.), newer_item.clone()]);
    assert!(with_newer.uses_newer_required());
    assert!(with_newer.needs_fallback());
    assert!(with_newer.needs_fallback_capture());

    let mut art = crate::Artwork::new([64, 64]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), with_newer.clone()).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Newer")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());
    let saved_provisional = save(&editor);
    let manifest = manifest_of(&saved_provisional);
    let vo = manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert_eq!(vo["data"]["fallback"]["interpolation"], "nearest");
    assert_eq!(vo["data"]["items"].as_array().unwrap().len(), 2);
    let reopened_provisional = open(saved_provisional);
    let preserved = reopened_provisional.objects.iter().next().unwrap().2;
    assert_eq!(preserved.interpolation, crate::authored::ImageInterpolation::Nearest);
    assert_eq!(preserved.vector.as_ref().unwrap().0.len(), 2);

    let j = Affine64([1., 0., 0., 1., 8., 8.]);
    let captured = with_newer.with_captured_fallback(fallback_image([24, 16]), j).unwrap();
    assert!(!captured.needs_fallback_capture());
    editor.perform(editor.document().vector_object_edit(occ, captured.clone()).unwrap()).unwrap();
    let saved_newer = save(&editor);
    let manifest = manifest_of(&saved_newer);
    let vo = manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert!(vo["data"].get("fallback").is_some());
    assert!(vo["data"]["fallback"].get("interpolation").is_none());
    assert_eq!(vo["data"]["items"].as_array().unwrap().len(), 2);

    let deleted_identity = captured.replace([(captured.find(ItemId(5)).unwrap(), None)]);
    assert!(!deleted_identity.uses_newer_required());
    assert!(!deleted_identity.needs_fallback());
    assert!(deleted_identity.fallback().is_none());
    editor.perform(editor.document().vector_object_edit(occ, deleted_identity).unwrap()).unwrap();
    let saved_plain = save(&editor);
    let manifest = manifest_of(&saved_plain);
    let vo = manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert!(vo["data"].get("fallback").is_none());

    let w = Affine64([2., 0., 0., 1., 14., -3.]);
    let transformed_newer = captured.with_transform(w).unwrap();
    let deleted_with_w = transformed_newer.replace([(transformed_newer.find(ItemId(5)).unwrap(), None)]);
    assert!(!deleted_with_w.uses_newer_required());
    assert!(deleted_with_w.needs_fallback());
    assert!(deleted_with_w.needs_fallback_capture());
    editor.perform(editor.document().vector_object_edit(occ, deleted_with_w.clone()).unwrap()).unwrap();
    let saved_w_provisional = save(&editor);
    let manifest = manifest_of(&saved_w_provisional);
    let vo = manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap();
    assert_eq!(vo["data"]["fallback"]["interpolation"], "nearest");
    let reopened_w_provisional = open(saved_w_provisional);
    assert_eq!(vector(&reopened_w_provisional).transform(), w);
    assert!(vector(&reopened_w_provisional).fallback().is_some_and(|fb| fb.stale));
    assert!(vector(&reopened_w_provisional).needs_fallback_capture());
    assert_eq!(vector(&reopened_w_provisional).record_count(), 1);
    let j2 = Affine64([1., 0., 0., 1., 6., 6.]);
    let recaptured = deleted_with_w.with_captured_fallback(fallback_image([28, 18]), j2).unwrap();
    assert_eq!(recaptured.fallback().unwrap().affine, w.compose(j2).canonical());
    editor.perform(editor.document().vector_object_edit(occ, recaptured).unwrap()).unwrap();
    let reopened = open(save(&editor));
    assert_eq!(vector(&reopened).transform(), w);
    assert!(vector(&reopened).fallback().is_some_and(|fb| !fb.stale) && !vector(&reopened).needs_fallback_capture());

    let cleared = vector(&reopened).cleared();
    assert!(cleared.needs_fallback() && cleared.fallback().is_none() && cleared.needs_fallback_capture());
    editor.perform(editor.document().vector_object_edit(occ, cleared).unwrap()).unwrap();
    let reopened_empty = open(save(&editor));
    assert_eq!(vector(&reopened_empty).transform(), w);
    assert_eq!(vector(&reopened_empty).record_count(), 0);
}

#[test]
fn outer_transform_w_round_trips_through_packages_sessions_transfers_and_bakes_on_copy_out() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let path = plain_line(1, [10., 20.], [30., 20.], 4.);
    let j = Affine64([1., 0., 0., 1., 5., 15.]);
    let w = Affine64([0., -1., -2., 0., 200., 180.]);
    let object = VectorObject::from_records(vec![Record::Path(path.clone())])
        .with_transform(w).unwrap()
        .with_captured_fallback(fallback_image([30, 12]), j).unwrap();

    let mut index = VectorIndex::default();
    assert_eq!(index.hit(&object, w.map([20., 20.]), 1.), Some(ItemId(1)));
    assert_eq!(index.hit(&object, [20., 20.], 1.), None);
    let [x0, y0, x1, y1] = w.map_bounds([10., 20., 30., 20.]);
    assert!(index.within(&object, [x0 - 2., y0 - 2., x1 + 2., y1 + 2.]).is_empty());
    assert_eq!(index.within(&object, [x0 - 5., y0 - 5., x1 + 5., y1 + 5.]), BTreeSet::from([ItemId(1)]));
    assert!(index.within(&object, [0., 0., 40., 40.]).is_empty());

    let ids = BTreeSet::from([ItemId(1)]);
    let (_, same_copies) = object.copies(&ids, &object).unwrap();
    assert_eq!(same_copies[0].path().unwrap().geometry, path.geometry);
    let (_, out_copies) = object.copies(&ids, &VectorObject::default()).unwrap();
    let baked = out_copies[0].path().unwrap();
    assert_eq!(baked.geometry.subpaths()[0].anchor(0).point(), w.map([10., 20.]));
    assert_eq!(baked.geometry.subpaths()[0].anchor(1).point(), w.map([30., 20.]));

    let mut art = crate::Artwork::new([256, 256]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), object.clone()).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Anchored")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());

    let saved = save(&editor);
    let reopened = open(saved);
    assert_eq!(vector(&reopened).transform(), w);
    assert_eq!(vector(&reopened).paths().next().unwrap().1.geometry, path.geometry);

    let edited = object.insert_front(vec![Record::Path(plain_line(2, [40., 40.], [50., 40.], 2.))]);
    assert!(edited.fallback().is_some_and(|fb| fb.stale && fb.image.same_owner(&object.fallback().unwrap().image)));
    assert!(edited.needs_fallback_capture());
    editor.perform(editor.document().vector_object_edit(occ, edited.clone()).unwrap()).unwrap();

    let session_capture = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let session = SavedSession::new(&session_capture, serde_json::json!({}), &cancel).unwrap();
    let mut loaded = session.load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork), &edited);
    loaded.editor.undo().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork), &object);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(vector(&adopted.artwork), &edited);

    let mut flip_doc = crate::Document::from_artwork(open(save(&crate::Editor::new(crate::Document::from_artwork(loaded.editor.document().artwork.clone()).unwrap())))).unwrap();
    let plan = flip_doc.canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 256], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    flip_doc.apply(crate::Edit::Batch(plan.edits)).unwrap();
    let flipped = vector(&flip_doc.artwork);
    let flip = Affine64([-1., 0., 0., 1., 256., 0.]);
    assert_eq!(flipped.transform(), flip.compose(w).canonical());
    assert_eq!(flipped.fallback().unwrap().affine, flip.compose(w.compose(j)).canonical());
    assert_eq!(flipped.paths().next().unwrap().1.geometry, path.geometry);
}

#[test]
fn max_scale_under_shear_and_picking_under_rotated_stretch() {
    let shear = Affine64([1., 0., 1., 1., 0., 0.]);
    let golden = (1. + 5.0f64.sqrt()) * 0.5;
    assert!((shear.max_scale() - golden).abs() < 1e-12, "got {}", shear.max_scale());

    let (sin, cos) = (30.0f64.to_radians().sin(), 30.0f64.to_radians().cos());
    let rotate = Affine64([cos, sin, -sin, cos, 0., 0.]);
    let stretch = Affine64([3., 0., 0., 1., 40., 25.]);
    let w = stretch.compose(rotate).canonical();
    assert!((w.max_scale() - 3.).abs() < 1e-12, "got {}", w.max_scale());

    let a = [120., 127.];
    let b = [140., 127.];
    let object = VectorObject::from_records(vec![Record::Path(plain_line(1, a, b, 2.))])
        .with_transform(w)
        .unwrap();
    let mut index = VectorIndex::default();
    let mid = w.map([130., 127.]);
    assert_eq!(index.hit(&object, mid, 1.), Some(ItemId(1)));
    assert_eq!(index.hit(&object, [130., 127.], 1.), None);

    let dir = w.map_vector([b[0] - a[0], b[1] - a[1]]);
    let len = dir[0].hypot(dir[1]);
    let normal = [-dir[1] / len, dir[0] / len];
    let near = [mid[0] + normal[0] * 4., mid[1] + normal[1] * 4.];
    assert_eq!(index.hit(&object, near, 4.), Some(ItemId(1)));
    let far = [mid[0] + normal[0] * 12., mid[1] + normal[1] * 12.];
    assert_eq!(index.hit(&object, far, 2.), None);
}

#[test]
fn copies_returns_error_when_baked_transform_exceeds_coordinate_range() {
    let path = plain_line(1, [100., 100.], [200., 100.], 2.);
    let huge = Affine64([1e7, 0., 0., 1e7, 0., 0.]);
    let source = VectorObject::from_records(vec![Record::Path(path)]).with_transform(huge).unwrap();
    let ids = BTreeSet::from([ItemId(1)]);
    assert!(source.copies(&ids, &VectorObject::default()).is_err());
}

#[test]
fn mixed_first_chunk_resaves_flips_checkpoints_and_transfers_cleanly() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let path = plain_line(1, [10., 15.], [60., 15.], 10.);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let mut mixed_bytes = encode_anchor(Affine64::default(), &None);
    mixed_bytes.extend(encode_chunk(&VectorChunk::new(vec![Record::Path(path.clone())])));
    let mut preserved = crate::authored::ImageObject::new(fallback_image([64, 26]));
    preserved.affine = w;
    preserved.vector = Some(crate::authored::PreservedVector(
        Arc::from([(serde_json::json!({"records": 2}), crate::authored::Resource::new(Arc::from(mixed_bytes)))]),
        Arc::from([]),
        Some(2),
    ));
    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let oh = art.objects.insert(crate::PortableId::random(), preserved).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), "Mixed")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let seed_bytes = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));

    let opened = open(seed_bytes);
    assert_eq!(vector(&opened).transform(), w);
    assert_eq!(vector(&opened).paths().next().unwrap().1, &path);
    assert!(vector(&opened).chunks()[0].encoded_len().is_none());

    let mut editor = crate::Editor::new(crate::Document::from_artwork(opened).unwrap());
    let resaved = open(save(&editor));
    assert_eq!(vector(&resaved).transform(), w);
    assert_eq!(vector(&resaved).paths().next().unwrap().1, &path);

    let session_cap = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork).transform(), w);
    assert_eq!(vector(&loaded.editor.document().artwork).paths().next().unwrap().1, &path);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(vector(&adopted.artwork).transform(), w);

    let plan = editor.document().canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 192], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    editor.perform(crate::Edit::Batch(plan.edits)).unwrap();
    let flipped = open(save(&editor));
    let expected = Affine64([-1., 0., 0., 1., 256., 0.]).compose(w).canonical();
    assert_eq!(vector(&flipped).transform(), expected);
    assert_eq!(vector(&flipped).paths().next().unwrap().1, &path);
}

#[test]
fn anchor_resource_identity_is_shared_across_duplicates_and_history_and_fresh_on_byte_change() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let path = plain_line(1, [10., 15.], [60., 15.], 10.);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let obj = VectorObject::from_records(vec![Record::Path(path.clone())])
        .with_transform(w).unwrap()
        .with_captured_fallback(fallback_image([64, 26]), j).unwrap();

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), obj.clone()).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Ink")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());
    let saved_single = save(&editor);
    let reopened = open(saved_single);
    let anchor_id = vector(&reopened).anchor_resource().unwrap().id();

    let mut ed = crate::Editor::new(crate::Document::from_artwork(reopened).unwrap());
    let layer = ed.document().artwork.occurrences.iter().next().unwrap().0;
    let (dup_edit, _) = ed.document().duplicate_layers_edit(&[layer], &ed.document().output().context).unwrap();
    ed.perform(dup_edit).unwrap();
    let dup_saved = save(&ed);
    let dup_reopened = open(dup_saved);
    let vecs: Vec<_> = dup_reopened.vectors.iter().map(|(_, _, v)| v).collect();
    assert_eq!(vecs.len(), 2);
    assert_eq!(vecs[0].anchor_resource().unwrap().id(), anchor_id);
    assert_eq!(vecs[1].anchor_resource().unwrap().id(), anchor_id);
    assert!(vecs[0].anchor_resource().unwrap().same_owner(vecs[1].anchor_resource().unwrap()));

    let mut ed2 = crate::Editor::new(crate::Document::from_artwork(dup_reopened).unwrap());
    let l0 = ed2.document().artwork.occurrences.iter().next().unwrap().0;
    let mut renamed = ed2.document().artwork.occurrences.get(l0).unwrap().clone();
    renamed.name = "Renamed".into();
    let rename_edit = crate::Edit::Occurrence(crate::RecordChange::replace(&ed2.document().artwork.occurrences, l0, Some(renamed)).unwrap());
    ed2.perform(rename_edit).unwrap();
    let plan = ed2.document().canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 192], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    ed2.perform(crate::Edit::Batch(plan.edits)).unwrap();

    let session_cap = ed2.capture_session(ed2.capture(2, Default::default()).unwrap()).unwrap();
    let mut loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert!(loaded.editor.undo().unwrap());
    assert!(loaded.editor.undo().unwrap());

    let transfer = super::transfer::PreparedTransfer::capture(&ed2.capture(2, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(adopted.artwork.vectors.iter().count(), 2);

    let j2 = Affine64([1., 0., 0., 1., 9., 4.]);
    let recaptured = ed2.document().scene().vector_layer(l0).unwrap().with_captured_fallback(fallback_image([64, 26]), j2).unwrap();
    assert_ne!(recaptured.anchor_resource().unwrap().id(), anchor_id);
    ed2.perform(ed2.document().vector_object_edit(l0, recaptured).unwrap()).unwrap();
    let session_cap2 = ed2.capture_session(ed2.capture(3, Default::default()).unwrap()).unwrap();
    let mut loaded2 = SavedSession::new(&session_cap2, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert!(loaded2.editor.undo().unwrap());
}

#[test]
fn session_recovery_keeps_newest_edit_on_preserved_vector_layers() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("capy-preserved-recovery-{}", crate::PortableId::random()));
    let _ = std::fs::remove_dir_all(&dir);
    let make_doc = |required_field: bool| -> crate::Document {
        let mut recs = vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))];
        let obj = if required_field {
            let w = Affine64([2., 0., 0., 1., 15., 7.]);
            let j = Affine64([1., 0., 0., 1., 3., 2.]);
            VectorObject::from_records(recs)
                .with_loaded_anchor(
                    w,
                    Some(VectorFallback { image: fallback_image([64, 26]), affine: w.compose(j).canonical(), anchor: j, stale: false }),
                    Some(Arc::from([UnknownProperty { tag: tag_word(99, 0, ValueClass::Data), value: Arc::from(*b"later") }])),
                    None,
                ).unwrap()
        } else {
            recs.push(Record::Opaque(OpaqueRecord { kind: kind_word(101), id: 0, properties: Arc::from([]) }));
            VectorObject::from_records(recs).with_transform(Affine64([2., 0., 0., 1., 15., 7.])).unwrap()
        };
        let mut art = crate::Artwork::new([256, 192]).unwrap();
        let vh = art.vectors.insert(crate::PortableId::random(), obj).unwrap();
        let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Future")).unwrap();
        let stack = art.compositions.get(art.root).unwrap().result;
        art.stacks.get_mut(stack).unwrap().entries.push(occ);
        let saved = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));
        let reopened = open(saved);
        assert_eq!(reopened.objects.iter().count(), 1);
        assert_eq!(reopened.vectors.iter().count(), 0);
        crate::Document::from_artwork(reopened).unwrap()
    };

    for (name, required_field) in [("future-provisional", false), ("future-field", true)] {
        let store_path = dir.join(name);
        let mut editor = crate::Editor::new(make_doc(required_field));
        let mut store = pollster::block_on(super::session_store::SessionStore::open(&store_path)).unwrap();
        let cap1 = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
        pollster::block_on(store.checkpoint(&cap1, serde_json::json!({}).into(), &cancel)).unwrap();

        let plan = editor.document().canvas_geometry_plan(
            &crate::CanvasGeometry::crop(crate::CanvasRect { origin: [3, 9], size: [224, 160] }),
            crate::ProjectLimits::default(),
        ).unwrap();
        editor.perform(crate::Edit::Batch(plan.edits)).unwrap();
        let cap2 = editor.capture_session(editor.capture(2, Default::default()).unwrap()).unwrap();
        pollster::block_on(store.checkpoint(&cap2, serde_json::json!({}).into(), &cancel)).unwrap();
        drop(store);

        let mut reopen_store = pollster::block_on(super::session_store::SessionStore::open(&store_path)).unwrap();
        let mut loaded = pollster::block_on(reopen_store.load(Default::default(), &cancel)).unwrap().unwrap();
        assert_eq!(loaded.editor.document().composition().size, [224, 160]);
        assert!(loaded.editor.undo().unwrap());
        assert_eq!(loaded.editor.document().composition().size, [256, 192]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn older_session_and_transfer_layouts_promote_anchored_vectors_with_undo() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let path = plain_line(1, [10., 15.], [60., 15.], 10.);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let mut bytes_anchor = encode_anchor(j, &None);
    let bytes_items = encode_chunk(&VectorChunk::new(vec![Record::Path(path.clone())]));
    let preserved_obj = |affine: Affine64| {
        let mut o = crate::authored::ImageObject::new(fallback_image([64, 26]));
        o.affine = affine;
        o.vector = Some(crate::authored::PreservedVector(
            Arc::from([
                (serde_json::json!({"records": 1}), crate::authored::Resource::new(Arc::from(bytes_anchor.clone()))),
                (serde_json::json!({"records": 1}), crate::authored::Resource::new(Arc::from(bytes_items.clone()))),
            ]),
            Arc::from([]),
            Some(2),
        ));
        o
    };
    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let oh = art.objects.insert(crate::PortableId::random(), preserved_obj(w.compose(j).canonical())).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), "OldCapy")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());
    let plan = editor.document().canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 192], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    editor.perform(crate::Edit::Batch(plan.edits)).unwrap();
    let _ = &mut bytes_anchor;

    let session_cap = editor.capture_session(editor.capture(2, Default::default()).unwrap()).unwrap();
    let saved_session = super::session_store::tests::SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap();
    let mut loaded = saved_session.load().unwrap();
    assert_eq!(loaded.editor.document().artwork.objects.iter().count(), 0);
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 1);
    let flipped_w = Affine64([-1., 0., 0., 1., 256., 0.]).compose(w).canonical();
    assert_eq!(vector(&loaded.editor.document().artwork).transform(), flipped_w);
    assert_eq!(vector(&loaded.editor.document().artwork).paths().next().unwrap().1, &path);
    assert!(loaded.editor.undo().unwrap());
    assert_eq!(vector(&loaded.editor.document().artwork).transform(), w);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(2, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(adopted.artwork.objects.iter().count(), 0);
    assert_eq!(adopted.artwork.vectors.iter().count(), 1);
    assert_eq!(vector(&adopted.artwork).transform(), flipped_w);
    assert_eq!(vector(&adopted.artwork).paths().next().unwrap().1, &path);
}

#[test]
fn leading_k11_is_excluded_from_the_vector_record_limit() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let filler = Record::Opaque(OpaqueRecord { kind: kind_word(94) | IGNORABLE | COPY_SAFE, id: 0, properties: Arc::from([]) });
    let repeated = crate::authored::Resource::new(Arc::new(VectorChunk::new(vec![filler.clone(); 64])));
    let mut chunks = vec![repeated.clone(); (MAX_RECORDS / 64) - 1];
    let mut first = vec![filler.clone(); 63];
    first.insert(0, Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.)));
    chunks.insert(0, crate::authored::Resource::new(Arc::new(VectorChunk::new(first))));
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let full = VectorObject::from_chunks(chunks.clone()).with_transform(w).unwrap();
    assert_eq!(full.record_count(), MAX_RECORDS);

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), full).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Limit")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());

    let saved = save(&editor);
    let reopened = open(saved);
    assert_eq!(reopened.objects.iter().count(), 0);
    assert_eq!(vector(&reopened).record_count(), MAX_RECORDS);
    assert_eq!(vector(&reopened).transform(), w);

    let session_cap = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(vector(&loaded.editor.document().artwork).record_count(), MAX_RECORDS);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks_data = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks_data)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(vector(&adopted.artwork).record_count(), MAX_RECORDS);

    chunks.push(crate::authored::Resource::new(Arc::new(VectorChunk::new(vec![filler]))));
    let over = VectorObject::from_chunks(chunks).with_transform(w).unwrap();
    assert_eq!(over.record_count(), MAX_RECORDS + 1);
    let mut art_over = editor.document().artwork.clone();
    *art_over.vectors.get_mut(vh).unwrap() = over;
    assert!(crate::Document::from_artwork(art_over.clone()).is_err());
    let base_prepared = super::codec::PreparedPackage::prepare(&editor.capture(1, Default::default()).unwrap(), None, &cancel).unwrap();
    let mut manifest_val: serde_json::Value = serde_json::from_slice(base_prepared.manifest()).unwrap();
    let (objects, inv) = super::artwork_records::encode(&art_over, &cancel).unwrap();
    let prepared = inv.prepare(&cancel).unwrap();
    let mut pack_bytes = Vec::new();
    std::io::Read::read_to_end(&mut prepared.reader(&cancel), &mut pack_bytes).unwrap();
    manifest_val["objects"] = serde_json::Value::Array(objects);
    manifest_val["resources"] = serde_json::Value::Array(prepared.entries.iter().map(|e| e.record.clone()).collect());
    let manifest_bytes = serde_json::to_vec(&manifest_val).unwrap();
    let mut over_bytes = Vec::new();
    let mut mime = std::io::Cursor::new(super::archive::MIMETYPE);
    let mut man = std::io::Cursor::new(manifest_bytes.as_slice());
    let mut p0 = std::io::Cursor::new(pack_bytes.as_slice());
    let mut members = vec![
        super::archive::InputMember { name: "mimetype", length: super::archive::MIMETYPE.len() as u64, crc32: super::archive::crc32(super::archive::MIMETYPE), input: &mut mime },
        super::archive::InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: super::archive::crc32(&manifest_bytes), input: &mut man },
        super::archive::InputMember { name: "data/tiles-1.bin", length: pack_bytes.len() as u64, crc32: super::archive::crc32(&pack_bytes), input: &mut p0 },
    ];
    super::archive::write_archive(&mut over_bytes, &mut members, 1 << 20).unwrap();
    let reopened_over = open(over_bytes);
    assert_eq!(reopened_over.vectors.iter().count(), 0);
    assert_eq!(reopened_over.objects.iter().count(), 1);
}

#[test]
fn stale_picture_survives_additive_edits_and_discards_on_removals_while_undo_keeps_its_own() {
    let manifest_fb = |bytes: &[u8]| -> serde_json::Value {
        let dir = super::archive::Directory::read(&mut std::io::Cursor::new(bytes), 16, 1 << 20).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(&dir.read_member(&mut std::io::Cursor::new(bytes), dir.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap();
        manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"]["fallback"].clone()
    };
    let p1 = plain_line(1, [10., 15.], [60., 15.], 10.);
    let p2 = plain_line(2, [10., 40.], [60., 40.], 10.);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let pic = fallback_image([64, 26]);
    let captured = VectorObject::from_records(vec![Record::Path(p1.clone())])
        .with_transform(w).unwrap()
        .with_captured_fallback(pic.clone(), j).unwrap();

    let added = captured.insert_front(vec![Record::Path(p2.clone())]);
    assert!(added.fallback().is_some_and(|fb| fb.stale && fb.image.same_owner(&pic) && fb.anchor == j && fb.affine == w.compose(j).canonical()));
    assert!(added.needs_fallback_capture());

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), captured.clone()).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Stale")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());
    editor.perform(editor.document().vector_object_edit(occ, added).unwrap()).unwrap();
    let saved_added = save(&editor);
    let fb_json = manifest_fb(&saved_added);
    assert_eq!(fb_json["interpolation"], "nearest");
    assert_eq!(fb_json["affine"], serde_json::json!(w.compose(j).canonical().0));
    let reopened_added = open(saved_added);
    let v_added = vector(&reopened_added);
    assert_eq!(v_added.transform(), w);
    assert!(v_added.fallback().is_some_and(|fb| fb.stale && fb.image.extent == [64, 26] && fb.anchor == j));
    assert!(v_added.needs_fallback_capture());

    let removed = captured.replace([(captured.find(ItemId(1)).unwrap(), None)]);
    assert!(removed.fallback().is_none() && removed.needs_fallback_capture());
    let mut hidden_p1 = p1.clone();
    hidden_p1.hidden = true;
    let hidden = captured.with_paths([(captured.find(ItemId(1)).unwrap(), hidden_p1)]).unwrap();
    assert!(hidden.fallback().is_none() && hidden.needs_fallback_capture());
    let erased = captured.erase(&mut VectorIndex::default(), &Eraser { from: [30., 15.], to: [30., 15.], radius: 8. }, EraseMode::Touched).unwrap();
    assert!(erased.fallback().is_none() && erased.needs_fallback_capture());

    editor.perform(editor.document().vector_object_edit(occ, erased).unwrap()).unwrap();
    let saved_erased = save(&editor);
    let fb_erased = manifest_fb(&saved_erased);
    assert_eq!(fb_erased["interpolation"], "nearest");
    assert_eq!(fb_erased["affine"], serde_json::json!(w.0));
    let reopened_erased = open(saved_erased);
    assert_eq!(vector(&reopened_erased).fallback().unwrap().image.extent, [1, 1]);
    assert!(vector(&reopened_erased).fallback().unwrap().stale);
    assert_eq!(vector(&reopened_erased).transform(), w);

    assert!(editor.undo().unwrap());
    assert!(editor.undo().unwrap());
    let restored = editor.document().scene().vector_layer(occ).unwrap();
    assert!(restored.fallback().is_some_and(|fb| !fb.stale && fb.image.same_owner(&pic)));
}

#[test]
fn unknown_k11_fields_survive_identity_w_and_path_edits_and_drop_non_copy_safe_on_v23_change() {
    let safe_prop = UnknownProperty { tag: tag_word(99, IGNORABLE | COPY_SAFE, ValueClass::Data), value: Arc::from(*b"safe") };
    let noncopy_prop = UnknownProperty { tag: tag_word(98, IGNORABLE, ValueClass::Data), value: Arc::from(*b"noncopy") };
    let flip = Affine64([-1., 0., 0., 1., 256., 0.]);
    let obj_safe = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))])
        .with_loaded_anchor(flip, None, Some(Arc::from([safe_prop.clone()])), None).unwrap()
        .with_captured_fallback(fallback_image([64, 26]), Affine64([1., 0., 0., 1., 3., 2.])).unwrap();
    let back_to_id = obj_safe.compose_transform(flip).unwrap();
    assert_eq!(back_to_id.transform(), Affine64::default());
    assert!(back_to_id.needs_fallback());
    assert_eq!(back_to_id.anchor_unknown().as_deref(), Some(std::slice::from_ref(&safe_prop)));

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), back_to_id).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Safe")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let reopened_safe = open(save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap())));
    assert_eq!(vector(&reopened_safe).transform(), Affine64::default());
    assert_eq!(vector(&reopened_safe).anchor_unknown().as_deref(), Some(std::slice::from_ref(&safe_prop)));

    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let obj_noncopy = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))])
        .with_loaded_anchor(w, None, Some(Arc::from([noncopy_prop.clone(), safe_prop.clone()])), None).unwrap();
    let after_add = obj_noncopy.insert_front(vec![Record::Path(plain_line(2, [10., 40.], [60., 40.], 10.))]);
    assert_eq!(after_add.anchor_unknown().as_deref(), Some(&[noncopy_prop.clone(), safe_prop.clone()][..]));
    let mut art2 = crate::Artwork::new([256, 192]).unwrap();
    let vh2 = art2.vectors.insert(crate::PortableId::random(), after_add.clone()).unwrap();
    let occ2 = art2.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh2), "NonCopy")).unwrap();
    let stack2 = art2.compositions.get(art2.root).unwrap().result;
    art2.stacks.get_mut(stack2).unwrap().entries.push(occ2);
    let reopened_noncopy = open(save(&crate::Editor::new(crate::Document::from_artwork(art2).unwrap())));
    assert_eq!(vector(&reopened_noncopy).anchor_unknown().as_deref(), Some(&[noncopy_prop, safe_prop.clone()][..]));

    let recaptured = vector(&reopened_noncopy).with_captured_fallback(fallback_image([64, 26]), Affine64([1., 0., 0., 1., 4., 5.])).unwrap();
    assert_eq!(recaptured.anchor_unknown().as_deref(), Some(std::slice::from_ref(&safe_prop)));
}

#[test]
fn clear_resets_plain_layers_and_preserves_anchored_or_slotted_layers() {
    let manifest_vo = |bytes: &[u8]| -> serde_json::Value {
        let dir = super::archive::Directory::read(&mut std::io::Cursor::new(bytes), 16, 1 << 20).unwrap();
        let manifest: serde_json::Value = serde_json::from_slice(&dir.read_member(&mut std::io::Cursor::new(bytes), dir.member("manifest.json").unwrap(), 1 << 20).unwrap()).unwrap();
        manifest["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"].clone()
    };

    let plain = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))]);
    let cleared_plain = plain.cleared();
    assert_eq!(cleared_plain, VectorObject::default());
    assert_eq!(cleared_plain.next_item(), 1);
    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), cleared_plain).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Plain")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let saved_plain = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));
    assert_eq!(manifest_vo(&saved_plain), serde_json::json!({}));
    assert_eq!(vector(&open(saved_plain)).next_item(), 1);

    let slot_prop = UnknownProperty { tag: tag_word(97, IGNORABLE | COPY_SAFE, ValueClass::Slots), value: Arc::from([0u8]) };
    let slotted = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))]).chunks().to_vec(),
        Arc::from([Slot::Image(fallback_image([16, 12]))]),
    ).with_loaded_anchor(Affine64::default(), None, Some(Arc::from([slot_prop.clone()])), None).unwrap();
    let cleared_slotted = slotted.cleared();
    assert_eq!(cleared_slotted.slots().len(), 1);
    assert_eq!(cleared_slotted.next_item(), 2);
    assert_eq!(cleared_slotted.anchor_unknown().as_deref(), Some(std::slice::from_ref(&slot_prop)));
    assert!(cleared_slotted.validate().is_ok());

    let mut art2 = crate::Artwork::new([256, 192]).unwrap();
    let vh2 = art2.vectors.insert(crate::PortableId::random(), cleared_slotted).unwrap();
    let occ2 = art2.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh2), "Slotted")).unwrap();
    let stack2 = art2.compositions.get(art2.root).unwrap().result;
    art2.stacks.get_mut(stack2).unwrap().entries.push(occ2);
    let reopened_slotted = open(save(&crate::Editor::new(crate::Document::from_artwork(art2).unwrap())));
    assert_eq!(vector(&reopened_slotted).slots().len(), 1);
    assert_eq!(vector(&reopened_slotted).next_item(), 2);
    assert_eq!(vector(&reopened_slotted).anchor_unknown().as_deref(), Some(std::slice::from_ref(&slot_prop)));

    let invalid_slot_prop = UnknownProperty { tag: tag_word(97, IGNORABLE | COPY_SAFE, ValueClass::Slots), value: Arc::from([1u8]) };
    let mut bad_path = plain_line(1, [10., 15.], [60., 15.], 10.);
    bad_path.unknown = Some(Arc::from([invalid_slot_prop]));
    let bad_obj = VectorObject::from_records(vec![Record::Path(bad_path)]);
    assert!(bad_obj.validate().is_err());
}

#[test]
fn shared_chunk_across_different_slot_counts_reuses_one_owner_and_recovers() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let shared_chunk = crate::authored::Resource::new(Arc::new(VectorChunk::new(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))])));
    let plain = VectorObject::from_chunks(vec![shared_chunk.clone()]);
    let slotted = VectorObject::with_slots(vec![shared_chunk], Arc::from([Slot::Image(fallback_image([16, 12]))]));

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    for (name, obj) in [("Plain", plain), ("Slotted", slotted)] {
        let vh = art.vectors.insert(crate::PortableId::random(), obj).unwrap();
        let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), name)).unwrap();
        art.stacks.get_mut(stack).unwrap().entries.push(occ);
    }
    let saved = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));
    let reopened = open(saved);
    let vectors: Vec<&VectorObject> = reopened.vectors.iter().map(|(_, _, v)| v).collect();
    assert_eq!(vectors.len(), 2);
    assert_eq!(vectors[0].chunks()[0].id(), vectors[1].chunks()[0].id());
    assert!(vectors[0].chunks()[0].same_owner(&vectors[1].chunks()[0]));

    let editor = crate::Editor::new(crate::Document::from_artwork(reopened).unwrap());
    let resaved = open(save(&editor));
    assert_eq!(resaved.vectors.iter().count(), 2);

    let session_cap = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    let loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 2);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(1, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks_data = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks_data)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(adopted.artwork.vectors.iter().count(), 2);
}

#[test]
fn shared_chunk_between_editable_and_locked_layers_shares_one_byte_owner() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let path = plain_line(1, [10., 15.], [60., 15.], 10.);
    let anchor_bytes = crate::authored::Resource::<[u8]>::from(encode_anchor(j, &None));
    let path_bytes = crate::authored::Resource::<[u8]>::from(encode_chunk(&VectorChunk::new(vec![Record::Path(path.clone())])));
    let future_bytes = crate::authored::Resource::<[u8]>::from(encode_chunk(&VectorChunk::new(vec![Record::Opaque(OpaqueRecord { kind: kind_word(101), id: 2, properties: Arc::from([]) })])));

    let make_preserved = |items: Vec<(serde_json::Value, crate::authored::Resource<[u8]>)>, next: u64| {
        let mut obj = crate::authored::ImageObject::new(fallback_image([64, 26]));
        obj.affine = w.compose(j).canonical();
        obj.vector = Some(crate::authored::PreservedVector(items.into(), Arc::from([]), Some(next)));
        obj
    };
    let editable_seed = make_preserved(vec![(serde_json::json!({"records": 1}), anchor_bytes.clone()), (serde_json::json!({"records": 1}), path_bytes.clone())], 2);
    let locked_seed = make_preserved(vec![(serde_json::json!({"records": 1}), anchor_bytes), (serde_json::json!({"records": 1}), path_bytes), (serde_json::json!({"records": 1}), future_bytes)], 3);

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    for (name, obj) in [("Editable", editable_seed), ("Locked", locked_seed)] {
        let oh = art.objects.insert(crate::PortableId::random(), obj).unwrap();
        let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), name)).unwrap();
        art.stacks.get_mut(stack).unwrap().entries.push(occ);
    }
    let bytes = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));
    let opened = open(bytes);
    assert_eq!(opened.vectors.iter().count(), 1);
    assert_eq!(opened.objects.iter().count(), 1);

    let mut editor = crate::Editor::new(crate::Document::from_artwork(opened).unwrap());
    let plan = editor.document().canvas_geometry_plan(&crate::CanvasGeometry::orient([256, 192], crate::ImageOrientation::FlipHorizontal), crate::ProjectLimits::default()).unwrap();
    editor.perform(crate::Edit::Batch(plan.edits)).unwrap();

    let resaved = open(save(&editor));
    assert_eq!(resaved.vectors.iter().count(), 1);
    assert_eq!(resaved.objects.iter().count(), 1);

    let session_cap = editor.capture_session(editor.capture(2, Default::default()).unwrap()).unwrap();
    let mut loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 1);
    assert_eq!(loaded.editor.document().artwork.objects.iter().count(), 1);
    assert!(loaded.editor.undo().unwrap());
    assert_eq!(vector(&loaded.editor.document().artwork).transform(), w);

    let transfer = super::transfer::PreparedTransfer::capture(&editor.capture(2, Default::default()).unwrap(), &cancel).unwrap();
    let descriptor = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks_data = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(descriptor, chunks_data)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
    assert_eq!(adopted.artwork.vectors.iter().count(), 1);
    assert_eq!(adopted.artwork.objects.iter().count(), 1);
}

#[test]
fn clear_fallback_images_have_independent_ids_and_share_within_clones_and_undo() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let captured = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))])
        .with_transform(w).unwrap()
        .with_captured_fallback(fallback_image([64, 26]), j).unwrap();

    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), captured).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Layer")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let mut editor = crate::Editor::new(crate::Document::from_artwork(art).unwrap());

    let cleared = editor.document().scene().vector_layer(occ).unwrap().cleared();
    assert!(cleared.save_fallback_image().is_some());
    assert!(cleared.save_fallback_image().unwrap().same_owner(cleared.clone().save_fallback_image().unwrap()));
    editor.perform(editor.document().vector_object_edit(occ, cleared).unwrap()).unwrap();
    let stage1 = save(&editor);

    let mut reopened = crate::Editor::new(crate::Document::from_artwork(open(stage1)).unwrap());
    let first = reopened.document().scene().order()[0];
    let (dup_edit, _) = reopened.document().duplicate_layers_edit(&[first], &reopened.document().output().context).unwrap();
    reopened.perform(dup_edit).unwrap();
    let added = reopened.document().scene().vector_layer(first).unwrap().insert_front(vec![Record::Path(plain_line(2, [10., 40.], [60., 40.], 10.))]);
    reopened.perform(reopened.document().vector_object_edit(first, added).unwrap()).unwrap();
    let cleared2 = reopened.document().scene().vector_layer(first).unwrap().cleared();
    reopened.perform(reopened.document().vector_object_edit(first, cleared2).unwrap()).unwrap();

    let stage2 = open(save(&reopened));
    assert_eq!(stage2.vectors.iter().count(), 2);

    let session_cap = reopened.capture_session(reopened.capture(3, Default::default()).unwrap()).unwrap();
    let mut loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 2);
    assert!(loaded.editor.undo().unwrap());
    assert!(loaded.editor.undo().unwrap());
}

#[test]
fn whole_layer_import_remaps_anchor_and_vector_resources_while_duplicate_keeps_sharing() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let initial = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 10.))]).with_transform(w).unwrap();
    let mut art = crate::Artwork::new([256, 192]).unwrap();
    let vh = art.vectors.insert(crate::PortableId::random(), initial).unwrap();
    let occ = art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Vector(vh), "Provisional")).unwrap();
    let stack = art.compositions.get(art.root).unwrap().result;
    art.stacks.get_mut(stack).unwrap().entries.push(occ);
    let provisional_bytes = save(&crate::Editor::new(crate::Document::from_artwork(art).unwrap()));

    let mut alt_editor = crate::Editor::new(crate::Document::from_artwork(open(provisional_bytes.clone())).unwrap());
    let alt_occ = alt_editor.document().scene().order()[0];
    let cleared_added = alt_editor.document().scene().vector_layer(alt_occ).unwrap().cleared().insert_front(vec![Record::Path(plain_line(2, [20., 50.], [80., 50.], 8.))]);
    alt_editor.perform(alt_editor.document().vector_object_edit(alt_occ, cleared_added).unwrap()).unwrap();
    let alternate_bytes = save(&alt_editor);

    let provisional_doc = crate::Document::from_artwork(open(provisional_bytes)).unwrap();
    let mut alternate = crate::Editor::new(crate::Document::from_artwork(open(alternate_bytes)).unwrap());
    let orig_occ = alternate.document().scene().order()[0];
    let orig_anchor_id = alternate.document().scene().vector_layer(orig_occ).unwrap().anchor_resource().unwrap().id();
    let (_, blank_edit) = alternate.document().create_vector_layer_edit("Blank", VectorObject::default(), None, 0).unwrap();
    alternate.perform(blank_edit).unwrap();
    let del_edit = alternate.document().delete_layers_edit(&[orig_occ]).unwrap();
    alternate.perform(del_edit).unwrap();

    let source_snap = provisional_doc.snapshot();
    let source_roots = provisional_doc.scene().order().to_vec();
    let (import_edit, imported) = alternate.document().import_layers_edit(&source_snap, &source_roots, None, 0, [0, 0]).unwrap();
    alternate.perform(import_edit).unwrap();
    let pasted_anchor_id = alternate.document().scene().vector_layer(imported[0]).unwrap().anchor_resource().unwrap().id();
    assert_eq!(pasted_anchor_id, orig_anchor_id);

    let (dup_edit, duped) = alternate.document().duplicate_layers_edit(&[imported[0]], &alternate.document().output().context).unwrap();
    alternate.perform(dup_edit).unwrap();
    let dup_vec = alternate.document().scene().vector_layer(duped[0]).unwrap();
    let pasted_vec = alternate.document().scene().vector_layer(imported[0]).unwrap();
    assert_eq!(dup_vec.anchor_resource().unwrap().id(), pasted_vec.anchor_resource().unwrap().id());
    assert!(dup_vec.anchor_resource().unwrap().same_owner(pasted_vec.anchor_resource().unwrap()));

    let saved = open(save(&alternate));
    assert_eq!(saved.vectors.iter().count(), 3);
    let session_cap = alternate.capture_session(alternate.capture(5, Default::default()).unwrap()).unwrap();
    let mut loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert!(loaded.editor.undo().unwrap());
    assert!(loaded.editor.undo().unwrap());
    assert!(loaded.editor.undo().unwrap());
}

#[test]
fn empty_replace_and_visible_ink_preserving_edits_keep_fallback_picture() {
    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let j = Affine64([1., 0., 0., 1., 3., 2.]);
    let pic = fallback_image([64, 26]);
    let p1 = plain_line(1, [10., 15.], [60., 15.], 10.);
    let captured = VectorObject::from_records(vec![Record::Path(p1.clone())])
        .with_transform(w).unwrap()
        .with_captured_fallback(pic.clone(), j).unwrap();

    let empty_then_add = captured.replace([]).insert_front(vec![Record::Path(plain_line(2, [10., 40.], [60., 40.], 10.))]);
    assert!(empty_then_add.fallback().is_some_and(|fb| fb.stale && fb.image.same_owner(&pic)));

    let pos = captured.find(ItemId(1)).unwrap();
    let locked = captured.with_paths([(pos, PathItem { locked: true, ..p1.clone() })]).unwrap();
    assert!(locked.fallback().is_some_and(|fb| !fb.stale && fb.image.same_owner(&pic)));

    let hidden_path = PathItem { hidden: true, ..plain_line(2, [10., 40.], [60., 40.], 10.) };
    let with_hidden = captured.insert_back(vec![Record::Path(hidden_path)]);
    assert!(with_hidden.fallback().is_some_and(|fb| !fb.stale && fb.image.same_owner(&pic)));

    let hidden_pos = with_hidden.find(ItemId(2)).unwrap();
    let deleted_hidden = with_hidden.replace([(hidden_pos, None)]);
    assert!(deleted_hidden.fallback().is_some_and(|fb| !fb.stale && fb.image.same_owner(&pic)));

    let deleted_visible = captured.replace([(pos, None)]);
    assert!(deleted_visible.fallback().is_none() && deleted_visible.needs_fallback_capture());
}

#[test]
fn stale_path_position_in_with_paths_returns_error_without_panicking() {
    let p1 = plain_line(1, [10., 15.], [60., 15.], 10.);
    let p2 = plain_line(2, [10., 40.], [60., 40.], 10.);
    let obj = VectorObject::from_records(vec![Record::Path(p1), Record::Path(p2.clone())]);
    let (pos0, _) = obj.paths().next().unwrap();
    let (pos1, _) = obj.paths().nth(1).unwrap();
    let shorter = obj.replace([(pos0, None)]);
    assert_eq!(shorter.with_paths([(pos1, p2)]), Err("A replaced path keeps its identity and place"));
}


#[test]
fn importing_fresh_layer_leaves_encoded_len_none_and_shared_editable_locked_paste_keeps_one_owner() {
    use super::session_store::tests::SavedSession;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut source = crate::Document::from_artwork(crate::Artwork::new([256, 192]).unwrap()).unwrap();
    let fresh = VectorObject::from_records(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 8.))]);
    assert!(fresh.chunks()[0].encoded_len().is_none());
    let (fresh_layer, add) = source.create_vector_layer_edit("Fresh", fresh, None, 0).unwrap();
    source.apply(add).unwrap();
    let mut dest = crate::Document::from_artwork(crate::Artwork::new([256, 192]).unwrap()).unwrap();
    let (import_edit, imported) = dest.import_layers_edit(&source.snapshot(), &[fresh_layer], None, 0, [0, 0]).unwrap();
    dest.apply(import_edit).unwrap();
    let imported_vec = dest.scene().vector_layer(imported[0]).unwrap();
    assert!(imported_vec.chunks()[0].encoded_len().is_none());
    assert!(source.scene().vector_layer(fresh_layer).unwrap().chunks()[0].encoded_len().is_none());
    assert_eq!(imported_vec.chunks()[0].id(), source.scene().vector_layer(fresh_layer).unwrap().chunks()[0].id());

    let w = Affine64([2., 0., 0., 1., 15., 7.]);
    let anchor = crate::authored::Resource::<[u8]>::from(encode_anchor(Affine64::default(), &None));
    let shared = crate::authored::Resource::<[u8]>::from(encode_chunk(&VectorChunk::new(vec![Record::Path(plain_line(1, [10., 15.], [60., 15.], 8.))])));
    let mut locked_chunk = Vec::new();
    put_varuint(&mut locked_chunk, kind_word(95));
    put_varuint(&mut locked_chunk, 2);
    put_varuint(&mut locked_chunk, 0);
    let locked_bytes = crate::authored::Resource::<[u8]>::from(locked_chunk);
    let mut seed_art = crate::Artwork::new([256, 192]).unwrap();
    let mut editable_obj = crate::authored::ImageObject::new(fallback_image([64, 26]));
    editable_obj.affine = w;
    editable_obj.vector = Some(crate::authored::PreservedVector(
        Arc::from([(serde_json::json!({"records": 1}), anchor.clone()), (serde_json::json!({"records": 1}), shared.clone())]),
        Arc::from([]),
        Some(2),
    ));
    let mut locked_obj = crate::authored::ImageObject::new(fallback_image([64, 26]));
    locked_obj.affine = Affine64([1., 0., 0., 1., 72., 80.]);
    locked_obj.vector = Some(crate::authored::PreservedVector(
        Arc::from([(serde_json::json!({"records": 1}), anchor), (serde_json::json!({"records": 1}), shared), (serde_json::json!({"records": 1}), locked_bytes)]),
        Arc::from([]),
        Some(3),
    ));
    let stack = seed_art.compositions.get(seed_art.root).unwrap().result;
    for (name, obj) in [("Edit", editable_obj), ("Lock", locked_obj)] {
        let oh = seed_art.objects.insert(crate::PortableId::random(), obj).unwrap();
        let occ = seed_art.occurrences.insert(crate::PortableId::random(), crate::Occurrence::new(crate::OccurrenceContent::Objects(oh), name)).unwrap();
        seed_art.stacks.get_mut(stack).unwrap().entries.push(occ);
    }
    let opened = crate::Document::from_artwork(open(save(&crate::Editor::new(crate::Document::from_artwork(seed_art).unwrap())))).unwrap();
    let roots = opened.scene().order().to_vec();
    let mut pasted = crate::Editor::new(crate::Document::from_artwork(crate::Artwork::new([256, 192]).unwrap()).unwrap());
    let (edit, _) = pasted.document().import_layers_edit(&opened.snapshot(), &roots, None, 0, [0, 0]).unwrap();
    pasted.perform(edit).unwrap();
    let pasted_vec = pasted.document().artwork.vectors.iter().next().unwrap().2;
    let pasted_lock = pasted.document().artwork.objects.iter().next().unwrap().2.vector.as_ref().unwrap();
    assert_eq!(pasted_vec.chunks()[0].id(), pasted_lock.0[1].1.id());
    assert!(pasted_vec.chunks()[0].wire_bytes_if_ready(pasted_vec.chunks()[0].id()).unwrap().same_owner(&pasted_lock.0[1].1));
    assert_eq!(pasted_vec.anchor_resource().unwrap().id(), pasted_lock.0[0].1.id());
    let resaved = open(save(&pasted));
    assert_eq!(resaved.vectors.iter().count(), 1);
    assert_eq!(resaved.objects.iter().count(), 1);
    let session_cap = pasted.capture_session(pasted.capture(2, Default::default()).unwrap()).unwrap();
    let loaded = SavedSession::new(&session_cap, serde_json::json!({}), &cancel).unwrap().load().unwrap();
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 1);
    assert_eq!(loaded.editor.document().artwork.objects.iter().count(), 1);
}

#[test]
fn vector_chunk_footprint_covers_kept_wire_bytes() {
    let mut records = Vec::new();
    for i in 1..=20u64 {
        let mut path = plain_line(i, [i as f64 * 3., 10.], [i as f64 * 3. + 40., 25.], 4.);
        path.name = Some(format!("Stroke {i}").into());
        records.push(Record::Path(path));
    }
    let unsaved = VectorObject::from_records(records);
    let unsaved_charge = crate::history_budget::Accounting::default().charge_vector(&unsaved);
    let mut ed = crate::Editor::new(crate::Document::from_artwork(crate::Artwork::new([256, 192]).unwrap()).unwrap());
    let (_, add) = ed.document().create_vector_layer_edit("Ink", unsaved, None, 0).unwrap();
    ed.perform(add).unwrap();
    let loaded_art = open(save(&ed));
    let loaded = vector(&loaded_art);
    let chunk = &loaded.chunks()[0];
    let encoded_len = chunk.encoded_len().expect("loaded chunk keeps wire bytes");
    let records_only: usize = 128
        + std::mem::size_of_val(chunk.records())
        + chunk.records().iter().filter_map(Record::path).map(|path| {
            64 + std::mem::size_of_val(path.geometry.subpaths())
                + path.geometry.subpaths().iter().flat_map(|s| s.runs()).map(|r| r.len() * std::mem::size_of::<Anchor>()).sum::<usize>()
                + path.style.entries.iter().map(|e| std::mem::size_of::<PaintEntry>() + match e {
                    PaintEntry::Stroke(s) => s.profile.as_ref().map_or(0, |p| p.knots().len() * 32),
                    PaintEntry::Opaque(o) => o.properties.len(),
                    PaintEntry::Fill(_) => 0,
                }).sum::<usize>()
        }).sum::<usize>();
    let loaded_charge = crate::history_budget::Accounting::default().charge_vector(loaded);
    assert_eq!(unsaved_charge, loaded_charge);
    assert!(loaded_charge >= records_only + encoded_len, "charge {loaded_charge} < records {records_only} + wire {encoded_len}");
}
