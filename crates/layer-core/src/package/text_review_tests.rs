use super::text_frame::{encode_balloon, resolve_vector_texts};
use super::text_result::encode_result;
use super::text_tests::{decode_frame, decode_result, decode_story};
use super::session_store::{CopyOffer, SessionStore, Steps};
use super::text_wire::{SetReader, WireWriter};
use super::values::DecodeError;
use super::vector_records::{self, Reading};
use crate::authored::{
    Affine64, Image, PortableId, Resource,
    text::*,
    vector::{
        Anchor, Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Slot,
        Style, Subpath, VectorChunk, VectorObject,
    },
};
use crate::color::RgbColor;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, atomic::AtomicBool};

fn u(v: u64) -> Vec<u8> { let mut w = WireWriter::new(); w.u(v); w.into_bytes() }
fn z(v: i64) -> Vec<u8> { let mut w = WireWriter::new(); w.z(v); w.into_bytes() }
fn q(vals: &[f64]) -> Vec<u8> { let mut w = WireWriter::new(); for &v in vals { w.q(v); } w.into_bytes() }
fn h(v: f32) -> Vec<u8> { v.to_le_bytes().to_vec() }
fn blob(b: &[u8]) -> Vec<u8> { let mut w = WireWriter::new(); w.blob(b); w.into_bytes() }
fn attr(num: u64, flags: u8, val: &[u8]) -> Vec<u8> { let mut w = WireWriter::new(); w.attr(num, flags, val); w.into_bytes() }
fn seq(items: &[&[u8]]) -> Vec<u8> {
    let mut out = u(items.len() as u64);
    for it in items { out.extend_from_slice(it); }
    out
}
fn cat(parts: &[&[u8]]) -> Vec<u8> { parts.iter().flat_map(|p| p.iter().copied()).collect() }
fn rec(kind: u64, props: &[u8], id: u64, flags: u64) -> Vec<u8> {
    cat(&[&u((kind << 4) | flags), &u(id), &blob(props)])
}
fn cov(refs: &[(u8, u64)]) -> Vec<u8> {
    let mut out = u(refs.len() as u64);
    for &(k, i) in refs { out.push(k); out.extend(u(i)); }
    out
}
fn draw_op(op: u8, body: &[u8]) -> Vec<u8> { cat(&[&[op], &blob(body)]) }
fn color18(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> { cat(&[&[0, 0], &h(r), &h(g), &h(b), &h(a)]) }
fn color_rec(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> { rec(4, &attr(13, 0, &color18(r, g, b, a)), 0, 0) }
fn black_fill() -> Vec<u8> { rec(2, &attr(7, 12, &color_rec(0., 0., 0., 1.)), 0, 0) }
fn unhex(s: &str) -> Vec<u8> {
    let h: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    h.as_chunks::<2>().0.iter().map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
}
fn with_fields(base: &[u8], changes: &[(u64, u8, Option<&[u8]>)]) -> Vec<u8> {
    let mut map: BTreeMap<u64, (u8, Vec<u8>)> = BTreeMap::new();
    let mut set = SetReader::new(base);
    while let Some((n, f, v)) = set.next_attr().unwrap() { map.insert(n, (f, v.to_vec())); }
    for &(n, f, v) in changes {
        match v {
            Some(bytes) => { map.insert(n, (f, bytes.to_vec())); }
            None => { map.remove(&n); }
        }
    }
    map.into_iter().flat_map(|(n, (f, v))| attr(n, f, &v)).collect()
}
fn test_img() -> Image {
    Image::new(crate::color::source::rgba8_source([4, 4], |x, y| [x as u8 * 60, y as u8 * 60, 200, 255]))
}
fn rect_geo(x: f64, y: f64, w: f64, h: f64) -> PathGeometry {
    let pts = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]].map(Anchor::corner);
    PathGeometry::new(vec![Subpath::new(&pts, true)]).unwrap()
}
fn spec_s() -> Vec<u8> {
    let d0 = attr(1, 0, &seq(&[&blob(b"A")]));
    let c0 = attr(1, 0, &u(0));
    cat(&[
        &attr(1, 0, b"A"),
        &attr(2, 0, &seq(&[&blob(&d0)])),
        &attr(3, 0, &seq(&[&blob(&c0)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &seq(&[&cat(&[&u(1), &u(0)])])),
        &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
    ])
}
fn spec_f() -> Vec<u8> {
    cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[40., 20.]))])
}
fn spec_r() -> Vec<u8> {
    let outline = cat(&[&[0], &u(1), &h(0.), &h(0.), &u(2), &[0], &h(1.), &h(0.), &[0], &h(0.), &h(1.)]);
    let inst = cat(&[&u(0), &[0, 0], &q(&[1., 0., 0., 1., 0., 0.])]);
    let draw = draw_op(0, &cat(&[&cov(&[(0, 0)]), &blob(&black_fill())]));
    cat(&[
        &attr(1, 0, &cat(&[&u(0), &u(1)])),
        &attr(2, 0, &[1, 0, 0, 0, 0]),
        &attr(3, 0, &u(0)),
        &attr(4, 0, &u(0)),
        &attr(5, 0, &u(0)),
        &attr(6, 0, &seq(&[&outline])),
        &attr(7, 0, &seq(&[&inst])),
        &attr(8, 0, &seq(&[&draw])),
        &attr(9, 0, &cov(&[(0, 0)])),
        &attr(10, 0, &q(&[1.])),
    ])
}
fn worked_text_editor() -> crate::Editor {
    let sb = spec_s();
    let fb = spec_f();
    let rb = spec_r();
    let mut st = CheckState::default();
    let s = decode_story(&sb, 0, &mut st).unwrap().unwrap();
    let f = decode_frame(&fb, 0, &mut st).unwrap().unwrap();
    decode_result(&rb, &[], &[], Some(&s), Some(&f), &mut st).unwrap().full.unwrap();
    let t = TextItem::new(ItemId(1), 0, 1, fb.into());
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut editor = crate::Editor::new(doc);
    let (_, edit) = editor.document().create_vector_layer_edit("Title", vo, None, 0).unwrap();
    editor.perform(edit).unwrap();
    editor
}
fn save_editor(editor: &crate::Editor) -> Vec<u8> {
    let cancel = AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).unwrap();
    let mut bytes = Vec::new();
    super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut bytes, &cancel).unwrap();
    bytes
}
fn open_outcome(bytes: Vec<u8>) -> super::codec::OpenOutcome {
    let cancel = AtomicBool::new(false);
    let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    super::codec::open(backing, Default::default(), &cancel).unwrap()
}
fn rewrite_package(base: &[u8], mutate: impl FnOnce(&mut Value, &mut Vec<u8>)) -> Vec<u8> {
    let dir = super::archive::Directory::read(&mut std::io::Cursor::new(base), 64, 16 << 20).unwrap();
    let man_raw = dir.read_member(&mut std::io::Cursor::new(base), dir.member("manifest.json").unwrap(), 16 << 20).unwrap();
    let mut manifest: Value = serde_json::from_slice(&man_raw).unwrap();
    let mut pack = match dir.member("data/tiles-1.bin") {
        Some(m) => dir.read_member(&mut std::io::Cursor::new(base), m, 64 << 20).unwrap(),
        None => Vec::new(),
    };
    mutate(&mut manifest, &mut pack);
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let mut out = Vec::new();
    let mut mime = std::io::Cursor::new(super::archive::MIMETYPE);
    let mut man = std::io::Cursor::new(manifest_bytes.as_slice());
    let mut p0 = std::io::Cursor::new(pack.as_slice());
    let mut members = vec![
        super::archive::InputMember { name: "mimetype", length: super::archive::MIMETYPE.len() as u64, crc32: super::archive::crc32(super::archive::MIMETYPE), input: &mut mime },
        super::archive::InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: super::archive::crc32(&manifest_bytes), input: &mut man },
    ];
    if !pack.is_empty() {
        members.push(super::archive::InputMember { name: "data/tiles-1.bin", length: pack.len() as u64, crc32: super::archive::crc32(&pack), input: &mut p0 });
    }
    super::archive::write_archive(&mut out, &mut members, 16 << 20).unwrap();
    out
}
fn append_pack_resource(manifest: &mut Value, pack: &mut Vec<u8>, kind: &str, encoding: &str, data: Value, bytes: &[u8]) -> PortableId {
    let id = PortableId::random();
    let offset = pack.len();
    pack.extend_from_slice(bytes);
    manifest["resources"].as_array_mut().unwrap().push(json!({
        "id": id,
        "type": kind,
        "data": data,
        "encoding": encoding,
        "location": {"pack": "data/tiles-1.bin", "offset": offset.to_string()},
        "bytes": bytes.len().to_string(),
        "crc32": format!("{:08x}", crc32fast::hash(bytes)),
    }));
    id
}
fn check_story_outcome(sb: &[u8]) -> (CheckOutcome, Option<u8>) {
    let mut st = CheckState::default();
    match decode_story(sb, 0, &mut st) {
        Err(e) => (e.outcome, Some(e.rule)),
        Ok(_) => (st.resolve(), st.primary.map(|e| e.rule)),
    }
}

#[test]
fn review5_f01_v7_children_and_trailing_bytes_invalid() {
    let v7_parent_with_child = unhex("b5 0c 00 00 c0 0c 00 00 00");
    let v3 = cat(&[&rec(2, &attr(7, 12, &v7_parent_with_child), 0, 0), &rec(6, b"", 0, 0)]);
    let k11 = rec(11, &attr(23, 0, &q(&[1., 0., 0., 1., 0., 0.])), 0, 0);
    let k5 = rec(5, &cat(&[
        &attr(3, 12, &v3),
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
    ]), 1, 0);
    let chunk = cat(&[&k11, &k5]);
    assert!(matches!(
        vector_records::decode_chunk(&chunk, 2, &mut Reading::slots(2)),
        Err(DecodeError::Invalid(_))
    ));
}

#[test]
fn review5_f02_session_store_checkpoint_close_reopen_and_two_checkpoints() {
    let cancel = AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("capy-r5-f02-{}", PortableId::random()));

    let p1 = dir.join("single");
    let editor = worked_text_editor();
    let mut store = pollster::block_on(super::session_store::SessionStore::open(&p1)).unwrap();
    let cap = editor.capture_session(editor.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store.checkpoint(&cap, json!({}).into(), &cancel)).unwrap();
    drop(store);
    let mut reopened = pollster::block_on(super::session_store::SessionStore::open(&p1)).unwrap();
    let loaded = pollster::block_on(reopened.load(Default::default(), &cancel)).unwrap().unwrap();
    assert_eq!(loaded.editor.document().artwork.vectors.iter().count(), 1);
    assert!(!loaded.editor.document().artwork.vectors.iter().next().unwrap().2.records().next().unwrap().1.text().unwrap().state.is_settled());

    let p2 = dir.join("two-gens");
    let blank_doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed2 = crate::Editor::new(blank_doc);
    let mut store2 = pollster::block_on(super::session_store::SessionStore::open(&p2)).unwrap();
    let cap1 = ed2.capture_session(ed2.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store2.checkpoint(&cap1, json!({}).into(), &cancel)).unwrap();

    let sb = spec_s();
    let fb = spec_f();
    let rb = spec_r();
    let mut st = CheckState::default();
    let s = decode_story(&sb, 0, &mut st).unwrap().unwrap();
    let f = decode_frame(&fb, 0, &mut st).unwrap().unwrap();
    decode_result(&rb, &[], &[], Some(&s), Some(&f), &mut st).unwrap().full.unwrap();
    let t = TextItem::new(ItemId(1), 0, 1, fb.into());
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let (_, edit) = ed2.document().create_vector_layer_edit("Title", vo, None, 0).unwrap();
    ed2.perform(edit).unwrap();
    let cap2 = ed2.capture_session(ed2.capture(2, Default::default()).unwrap()).unwrap();
    pollster::block_on(store2.checkpoint(&cap2, json!({}).into(), &cancel)).unwrap();
    drop(store2);

    let mut reopened2 = pollster::block_on(super::session_store::SessionStore::open(&p2)).unwrap();
    let loaded2 = pollster::block_on(reopened2.load(Default::default(), &cancel)).unwrap().unwrap();
    assert_eq!(loaded2.editor.document().artwork.vectors.iter().count(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn review5_f03_protected_v22_target_delete_or_modify_refused() {
    let s_settled = cat(&[&spec_s(), &unhex("e0 07 00")]);
    let mut t = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t.links = Box::from([ItemId(2)]);
    let p2 = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    let obj = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t)), Record::Path(p2.clone())]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(s_settled)), Slot::TextResult(Resource::from(spec_r()))]),
    );
    obj.validate().unwrap();
    let pos2 = obj.find(ItemId(2)).unwrap();
    let deleted = obj.replace([(pos2, None)]);
    assert!(deleted.validate_changed(&obj).is_err());
    assert!(deleted.validate().is_err());

    let moved_p2 = p2.transformed(Affine64([1., 0., 0., 1., 20., 0.]), true).unwrap();
    let modified = obj.with_paths([(pos2, moved_p2)]).unwrap();
    assert!(modified.validate_changed(&obj).is_ok());

    let mut balloon_path = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    balloon_path.balloon = Some(Arc::new(BalloonRecipe {
        next_key: 2,
        bodies: Box::from([BalloonBody { key: 1, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse }]),
        tails: Box::default(),
    }));
    let op = cat(&[&[1], &u(0), &u(1)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    let area_f = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg]))]);
    let mut st = CheckState::default();
    let s = decode_story(&spec_s(), 0, &mut st).unwrap().unwrap();
    let f = decode_frame(&area_f, 1, &mut st).unwrap().unwrap();
    decode_result(&spec_r(), &[], &[], Some(&s), Some(&f), &mut st).unwrap().full.unwrap();
    let mut t_ed = TextItem::new(ItemId(1), 0, 1, area_f.into());
    t_ed.links = Box::from([ItemId(2)]);
    let obj_ed = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_ed)), Record::Path(balloon_path)]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
    );
    obj_ed.validate().unwrap();
    let mut sel = BTreeSet::new();
    sel.insert(ItemId(2));
    let moved_balloon = obj_ed.transform_items(&sel, Affine64([1., 0., 0., 1., 20., 0.]), true).unwrap();
    assert!(moved_balloon.validate_changed(&obj_ed).is_ok());
}

#[test]
fn review5_f04_clip_change_discards_visible_fallback() {
    let mut p = PathItem::new(
        ItemId(1),
        Arc::new(rect_geo(0., 0., 10., 10.)),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
    );
    p.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero)));
    let obj = VectorObject::from_records(vec![Record::Path(p.clone())])
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    assert!(obj.fallback().is_some_and(|fb| !fb.stale));
    let mut shrunk = p;
    shrunk.clip = Some(Arc::new((rect_geo(0., 0., 1., 1.), FillRule::NonZero)));
    let pos = obj.find(ItemId(1)).unwrap();
    let changed = obj.with_paths([(pos, shrunk)]).unwrap();
    assert!(changed.fallback().is_none());
}

#[test]
fn review5_f05_u64_max_id_exhaustion_single_and_batch_refused() {
    let p2 = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    let p3 = PathItem::new(ItemId(3), Arc::new(rect_geo(20., 0., 10., 10.)), Arc::new(Style::default()));
    let at_max = VectorObject::from_records(vec![Record::Path(p2.clone())]).with_next_item(u64::MAX);
    assert!(at_max.allocate_ids().next().is_none());
    let one: BTreeSet<ItemId> = [ItemId(2)].into_iter().collect();
    assert!(at_max.copies(&one, &at_max).is_err());

    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (bottom, e1) = ed.document().create_vector_layer_edit("Bottom", at_max.clone(), None, 0).unwrap();
    ed.perform(e1).unwrap();
    let (top, e2) = ed.document().create_vector_layer_edit("Top", VectorObject::from_records(vec![Record::Path(p2.clone())]), None, 0).unwrap();
    ed.perform(e2).unwrap();
    let mut working = ed.document().working.clone();
    working.occurrence = Some(top);
    working.layer_selection = [top].into();
    working.layer_anchor = Some(top);
    ed.perform(crate::Edit::Working(working)).unwrap();
    assert_eq!(ed.document().merge_rasterizes(crate::MergeKind::Down), vec![top, bottom]);

    let near_max = VectorObject::from_records(vec![Record::Path(p2), Record::Path(p3)]).with_next_item(u64::MAX - 1);
    let (new_ids, copied_one) = near_max.copies(&one, &near_max).unwrap();
    assert_eq!(copied_one[0].id(), Some(ItemId(u64::MAX - 1)));
    assert_eq!(new_ids, [ItemId(u64::MAX - 1)].into_iter().collect());
    let two: BTreeSet<ItemId> = [ItemId(2), ItemId(3)].into_iter().collect();
    assert!(near_max.copies(&two, &near_max).is_err());
}

#[test]
fn review5_f06_path_transform_moves_clip_with_geometry() {
    let mut p = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    p.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero)));
    let moved = p.transformed(Affine64([1., 0., 0., 1., 20., 0.]), true).unwrap();
    let (clip_geo, rule) = moved.clip.as_ref().unwrap().as_ref();
    assert_eq!(*rule, FillRule::NonZero);
    assert_eq!(clip_geo.subpaths()[0].anchor(0).point(), [20., 0.]);
    assert_eq!(clip_geo.subpaths()[0].anchor(2).point(), [30., 10.]);
    assert_eq!(moved.geometry.subpaths()[0].anchor(0).point(), [20., 0.]);
}

#[test]
fn review5_f07_async_open_always_pending_byte_source() {
    struct AlwaysPendingSource(Arc<[u8]>);
    impl super::ByteSource for AlwaysPendingSource {
        fn byte_len(&self) -> u64 { self.0.len() as u64 }
        fn poll(&self, _offset: u64, _len: usize) -> Result<super::RangeState, String> {
            Ok(super::RangeState::Pending)
        }
        fn wait(&self, offset: u64, len: usize) -> super::store_io::FileFuture<'_, super::ByteRange> {
            let data = self.0.clone();
            Box::pin(async move {
                let start = offset as usize;
                super::ByteRange::new(data, start..start + len).map_err(str::to_string)
            })
        }
    }
    let bytes = save_editor(&worked_text_editor());
    let backing = super::ImmutableBacking::new(Arc::new(AlwaysPendingSource(Arc::from(bytes)))).unwrap();
    let cancel = AtomicBool::new(false);
    let outcome = pollster::block_on(super::codec::open_async_with_budget(
        backing,
        Default::default(),
        &cancel,
        crate::MemoryBudget::process(),
    )).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork, .. } = outcome else { panic!("expected Candidate, got {outcome:?}"); };
    assert_eq!(artwork.vectors.iter().count(), 1);
    assert!(!artwork.vectors.iter().next().unwrap().2.records().next().unwrap().1.text().unwrap().state.is_settled());
}

#[test]
fn review5_f08_over_limit_unused_story_slot_in_open_and_verified_transfer() {
    let zlib_26 = unhex("78 01 00 00 00 ff ff 00 00 00 ff ff 00 00 00 ff ff 01 00 00 ff ff 00 00 00 01");
    assert_eq!(zlib_26.len(), 26);
    let base = save_editor(&worked_text_editor());
    let mutated = rewrite_package(&base, |manifest, pack| {
        let unused_id = append_pack_resource(
            manifest,
            pack,
            "capy.text-story/1",
            "capy.deflate-bytes/1",
            json!({"decoded_bytes": "0"}),
            &zlib_26,
        );
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vec_obj["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": unused_id}));
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(mutated) else { panic!("expected Candidate"); };
    let v = artwork.vectors.iter().next().unwrap().2;
    assert_eq!(v.slots().len(), 3);
    assert!(matches!(v.slots()[2], Slot::Resource(_)));

    let cancel = AtomicBool::new(false);
    let ed = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let cap = ed.capture(1, Default::default()).unwrap();
    let transfer = pollster::block_on(super::transfer::PreparedTransfer::capture_async(
        &cap, &None, &cancel, &crate::MemoryBudget::process(),
    )).unwrap();
    let desc = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
    let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
    let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(desc, chunks))
        .unwrap()
        .adopt_verified(Default::default(), &cancel)
        .unwrap();
    let v2 = adopted.artwork.vectors.iter().next().unwrap().2;
    assert_eq!(v2.slots().len(), 3);
    assert!(matches!(v2.slots()[2], Slot::Resource(_)));
}

#[test]
fn review5_f09_unsupported_color_space_is_picture_not_invalid() {
    let bad_c = rec(4, &attr(13, 0, &cat(&[&[4, 0], &h(0.), &h(0.), &h(0.), &h(0.)])), 0, 0);
    let v3 = cat(&[&rec(2, &attr(7, 12, &bad_c), 0, 0), &rec(6, b"", 0, 0)]);
    let k5 = rec(5, &cat(&[
        &attr(3, 12, &v3),
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
    ]), 1, 0);
    assert!(matches!(
        vector_records::decode_chunk(&k5, 1, &mut Reading::slots(2)),
        Err(DecodeError::Unsupported(_))
    ));
}

#[test]
fn review5_f10_w_underflow_and_inverse_overflow_lock_only_that_vector() {
    let mut ed = worked_text_editor();
    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1),
        Arc::new(rect_geo(0., 0., 10., 10.)),
        Arc::new(Style::default()),
    ))]);
    let (_, edit) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(edit).unwrap();
    let base = save_editor(&ed);
    for (j_x, hf_x) in [(1e200_f64, 1e-200_f64), (1e115_f64, 1e-200_f64)] {
        let mutated = rewrite_package(&base, |manifest, pack| {
            let anchor_bytes = vector_records::encode_anchor(Affine64([j_x, 0., 0., 1., 0., 0.]), &None);
            let anchor_id = append_pack_resource(
                manifest,
                pack,
                "capy.vector-items/1",
                "capy.vector-records/1",
                json!({"records": 1}),
                &anchor_bytes,
            );
            let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut()
                .find(|r| r["type"] == "capy.vector-object/1" && r["data"].get("fallback").is_some()).unwrap();
            vec_obj["data"]["items"].as_array_mut().unwrap()[0] = json!({"ref": anchor_id});
            vec_obj["data"]["fallback"]["affine"] = json!([hf_x, 0.0, 0.0, 1.0, 0.0, 0.0]);
        });
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(mutated) else { panic!("expected Candidate for j_x={j_x}"); };
        assert_eq!(artwork.vectors.iter().count(), 1);
        assert_eq!(artwork.objects.iter().count(), 1);
        assert_eq!(artwork.paint.iter().count(), 1);
    }
}

#[test]
fn review5_f12_unsupported_slot_with_ref_or_non_image_object_locks_only_that_vector() {
    let mut ed = worked_text_editor();
    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1),
        Arc::new(rect_geo(0., 0., 10., 10.)),
        Arc::new(Style::default()),
    ))]);
    let (_, edit) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(edit).unwrap();
    let base = save_editor(&ed);

    let mut extra_target_id = PortableId::random();
    let with_ref_slot = rewrite_package(&base, |manifest, pack| {
        extra_target_id = append_pack_resource(
            manifest,
            pack,
            "future.target/1",
            "raw",
            json!({}),
            b"closure-target",
        );
        let fut_id = append_pack_resource(
            manifest,
            pack,
            "future.element/1",
            "raw",
            json!({"ref": extra_target_id}),
            &[1],
        );
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1" && r["data"].get("fallback").is_some()).unwrap();
        vec_obj["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": fut_id}));
    });
    assert!(matches!(open_outcome(with_ref_slot), super::codec::OpenOutcome::Preserved { .. }));

    let with_story_ref_slot = rewrite_package(&base, |manifest, pack| {
        let story_id = manifest["resources"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.text-story/1").unwrap()["id"].as_str().unwrap().to_string();
        let fut_id = append_pack_resource(
            manifest,
            pack,
            "future.element/1",
            "raw",
            json!({"ref": story_id}),
            &[1],
        );
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1" && r["data"].get("fallback").is_some()).unwrap();
        vec_obj["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": fut_id}));
    });
    assert!(matches!(open_outcome(with_story_ref_slot), super::codec::OpenOutcome::Preserved { .. }));

    let with_obj_slot = rewrite_package(&base, |manifest, _| {
        let target_id = manifest["objects"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.paint-source/2").unwrap()["id"].as_str().unwrap().to_string();
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1" && r["data"].get("fallback").is_some()).unwrap();
        vec_obj["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": target_id}));
    });
    assert!(matches!(open_outcome(with_obj_slot), super::codec::OpenOutcome::Preserved { .. }));
}

#[test]
fn review5_f13_shared_4mib_story_1024_texts_and_1m_pens() {
    let four_mib = vec![b'A'; MAX_STORY_TEXT];
    let d0 = attr(1, 0, &seq(&[&blob(b"A")]));
    let c0 = attr(1, 0, &u(0));
    let big_s = cat(&[
        &attr(1, 0, &four_mib),
        &attr(2, 0, &seq(&[&blob(&d0)])),
        &attr(3, 0, &seq(&[&blob(&c0)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &seq(&[&cat(&[&u(MAX_STORY_TEXT as u64), &u(0)])])),
        &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
    ]);
    let big_r = with_fields(&spec_r(), &[(1, 0, Some(&cat(&[&u(0), &u(MAX_STORY_TEXT as u64)])))]);
    let fb: Arc<[u8]> = spec_f().into();

    let mut chunks = Vec::with_capacity(16);
    for ci in 0..16u64 {
        let recs: Vec<Record> = (0..64u64).map(|i| {
            let id = ci * 64 + i + 1;
            Record::Text(Box::new(TextItem::new(ItemId(id), 0, 1, fb.clone())))
        }).collect();
        chunks.push(Resource::from(Arc::new(VectorChunk::new(recs))));
    }
    let slots: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(big_s.clone())), Slot::TextResult(Resource::from(big_r))]);
    resolve_vector_texts(&mut chunks, &slots).unwrap();

    let mut first_story: Option<Arc<Story>> = None;
    let mut first_result: Option<Arc<TextResult>> = None;
    let mut count = 0usize;
    for chunk in &chunks {
        for r in chunk.records() {
            let Record::Text(t) = r else { panic!(); };
            let TextState::Editable { story, result: Some(result), .. } = &t.state else { panic!("expected editable"); };
            match &first_story {
                None => { first_story = Some(story.clone()); first_result = Some(result.clone()); }
                Some(s0) => {
                    assert!(Arc::ptr_eq(s0, story));
                    assert!(Arc::ptr_eq(first_result.as_ref().unwrap(), result));
                }
            }
            count += 1;
        }
    }
    assert_eq!(count, 1024);

    let mut s7_val = u(MAX_LIST as u64);
    let len_4m = u(MAX_STORY_TEXT as u64);
    s7_val.reserve(MAX_LIST * 8);
    for mark in 1..=(MAX_LIST as u64) {
        let mut w = WireWriter::new();
        w.u(mark);
        s7_val.extend_from_slice(&w.into_bytes());
        s7_val.push(2);
        s7_val.push(0);
        s7_val.extend_from_slice(&len_4m);
        s7_val.push(0);
    }
    let big_pens_s = cat(&[&big_s, &attr(7, 0, &s7_val), &attr(9, 0, &u(MAX_LIST as u64 + 1))]);
    assert!(big_pens_s.len() <= MAX_STORY_BYTES);
    let (outcome, _) = check_story_outcome(&big_pens_s);
    assert_eq!(outcome, CheckOutcome::Settled);
}

#[test]
fn review5_f14_writer_refuses_reader_table_limits() {
    let base_slots: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]);
    let mut t_v19_bad = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_v19_bad.media = vec![0usize; MAX_LIST + 1].into();
    let v_v19_bad = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t_v19_bad))]).chunks().to_vec(), base_slots.clone());
    assert!(v_v19_bad.validate().is_err());

    let mut t_v19_ok = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_v19_ok.media = vec![0usize; MAX_LIST].into();
    let v_v19_ok = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t_v19_ok))]).chunks().to_vec(), base_slots.clone());
    assert!(v_v19_ok.validate().is_ok());

    let mut t_v22_bad = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_v22_bad.links = vec![ItemId(1); MAX_LIST + 1].into();
    let v_v22_bad = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t_v22_bad))]).chunks().to_vec(), base_slots.clone());
    assert!(v_v22_bad.validate().is_err());

    let mut t_v22_ok = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_v22_ok.links = vec![ItemId(1); MAX_LIST].into();
    let v_v22_ok = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t_v22_ok))]).chunks().to_vec(), base_slots);
    assert!(v_v22_ok.validate().is_ok());
}

#[test]
fn review5_f15_ignorable_nested_property_depth_63_vs_64() {
    let build = |n: usize| {
        let mut nested = Vec::new();
        for _ in 0..n { nested.extend(unhex("c5 0c 00 00")); }
        nested.extend(std::iter::repeat_n(0u8, n));
        rec(5, &cat(&[
            &attr(15, 8, &u(0)),
            &attr(16, 8, &u(1)),
            &attr(18, 0, &spec_f()),
            &attr(99, 13, &nested),
        ]), 1, 0)
    };
    let mut r63 = Reading::slots(2);
    assert!(vector_records::decode_object(&[(&build(63), 1)], &mut r63).is_ok());
    let mut r64 = Reading::slots(2);
    assert!(matches!(vector_records::decode_object(&[(&build(64), 1)], &mut r64), Err(DecodeError::Unsupported(_))));
}

#[test]
fn review5_f16_all_8_table_cases_picture_does_not_hide_invalid() {
    let k8_no_end = rec(8, &attr(26, 0, &q(&[2.])), 1, 4);
    assert!(matches!(vector_records::decode_object(&[(&k8_no_end, 1)], &mut Reading::slots(2)), Err(DecodeError::Unsupported(_))));

    let k5_bad_v17_and_v22 = rec(5, &cat(&[
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(17, 0, &[0u8; 48]),
        &attr(18, 0, &spec_f()),
        &attr(22, 4, &u(2)),
    ]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k5_bad_v17_and_v22, 1)], &mut Reading::slots(2)), Err(DecodeError::Unsupported(_))));

    let base = save_editor(&worked_text_editor());
    let missing_v15_broken_v18 = rewrite_package(&base, |manifest, pack| {
        let k5 = rec(5, &cat(&[
            &attr(16, 8, &u(1)),
            &attr(18, 0, &unhex("20 00")),
        ]), 1, 0);
        let id = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &k5);
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vec_obj["data"]["items"].as_array_mut().unwrap()[1] = json!({"ref": id});
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(missing_v15_broken_v18) else { panic!("missing V15 + broken V18 must lock vector"); };
    assert_eq!(artwork.vectors.iter().count(), 0);
    assert_eq!(artwork.objects.iter().count(), 1);

    let k11_no_v23 = rec(11, &attr(31, 0, &[0]), 0, 0);
    assert!(matches!(vector_records::decode_object(&[(&k11_no_v23, 1)], &mut Reading::slots(2)), Err(DecodeError::Unsupported(_))));

    let k99_bad_slot = rec(99, &attr(99, 8, &[3]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k99_bad_slot, 1)], &mut Reading::slots(3)), Err(DecodeError::Invalid(_))));
    let k5_bad_slot = rec(5, &cat(&[
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
        &attr(99, 8, &[3]),
    ]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k5_bad_slot, 1)], &mut Reading::slots(3)), Err(DecodeError::Invalid(_))));

    let bad_k3_v8 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(8, 0, &cat(&[&u(1u64 << 31), &[0]]))]), 0, 0);
    let k5_v8 = rec(5, &cat(&[
        &attr(3, 12, &cat(&[&bad_k3_v8, &rec(6, b"", 0, 0)])),
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
    ]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k5_v8, 1)], &mut Reading::slots(2)), Err(DecodeError::Unsupported(_))));

    let bad_v1 = cat(&[&[1, 1, 0, 0], &z(16_777_217), &z(0), &[0]]);
    let k1_v1 = rec(1, &attr(1, 0, &bad_v1), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k1_v1, 1)], &mut Reading::default()), Err(DecodeError::Unsupported(_))));

    let bad_v12 = cat(&[&[1], &u(1u64 << 32), &[5]]);
    let k3_v12 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(12, 0, &bad_v12)]), 0, 0);
    let k1_v12 = rec(1, &cat(&[&attr(1, 0, &vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.))), &attr(3, 12, &k3_v12)]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&k1_v12, 1)], &mut Reading::default()), Err(DecodeError::Unsupported(_))));

    let invalid_with_fb = rewrite_package(&base, |manifest, pack| {
        let id = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &k5_bad_slot);
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vec_obj["data"]["items"].as_array_mut().unwrap()[1] = json!({"ref": id});
    });
    let super::codec::OpenOutcome::Candidate { artwork: locked, .. } = open_outcome(invalid_with_fb) else { panic!("Invalid vector stream with fallback must lock"); };
    assert_eq!(locked.vectors.iter().count(), 0);
    assert_eq!(locked.objects.iter().count(), 1);
    let orig_bytes: Vec<u8> = locked.objects.iter().next().unwrap().2.vector.as_ref().unwrap().0[1].1.to_vec();
    assert_eq!(orig_bytes, k5_bad_slot);
    let resaved = save_editor(&crate::Editor::new(crate::Document::from_artwork(locked).unwrap()));
    let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(resaved) else { panic!("resaved locked vector must reopen"); };
    assert_eq!(reopened.objects.iter().next().unwrap().2.vector.as_ref().unwrap().0[1].1.as_ref(), k5_bad_slot.as_slice());
}

#[test]
fn review5_f17_generic_walk_checks_ledger_flags() {
    let k99_bad_v13 = rec(99, &attr(13, 1, &[0]), 1, 1);
    assert!(vector_records::decode_object(&[(&k99_bad_v13, 1)], &mut Reading::slots(2)).is_ok());

    let k99_parent_bad_child = cat(&[
        &rec(99, b"", 1, 5),
        &rec(5, &attr(15, 9, &[0]), 2, 1),
        &[0],
    ]);
    assert!(vector_records::decode_object(&[(&k99_parent_bad_child, 3)], &mut Reading::slots(2)).is_ok());

    let rg = vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.));
    let path_altered_v13 = rec(1, &cat(&[&attr(1, 0, &rg), &attr(13, 1, &[0])]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&path_altered_v13, 1)], &mut Reading::default()), Err(DecodeError::Invalid(_))));
}

#[test]
fn review5_f18_and_review6_f03_named_paints_picture_and_dot_knots_use() {
    let rg = vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.));
    let named_k2 = rec(2, &attr(7, 12, &color_rec(0., 0., 0., 1.)), 2, 0);
    let p_k2 = rec(1, &cat(&[&attr(1, 0, &rg), &attr(3, 12, &named_k2)]), 1, 0);
    assert!(vector_records::decode_object(&[(&p_k2, 1)], &mut Reading::default()).is_ok());

    let named_k4 = rec(4, &attr(13, 0, &color18(0., 0., 0., 1.)), 2, 0);
    let p_k4 = rec(1, &cat(&[&attr(1, 0, &rg), &attr(3, 12, &rec(2, &attr(7, 12, &named_k4), 0, 0))]), 1, 0);
    assert!(vector_records::decode_object(&[(&p_k4, 1)], &mut Reading::default()).is_ok());

    let t_named_k2 = rec(5, &cat(&[
        &attr(3, 12, &cat(&[&named_k2, &rec(6, b"", 0, 0)])),
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
    ]), 1, 0);
    assert!(matches!(vector_records::decode_object(&[(&t_named_k2, 1)], &mut Reading::slots(2)), Err(DecodeError::Unsupported(_))));

    let open_dot = unhex("01 01 00 00 00 00");
    let knot_seg0 = cat(&[&[1, 0, 5], &h(1.)]);
    let stroke_seg0 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(12, 0, &knot_seg0)]), 0, 0);
    let p_dot = rec(1, &cat(&[&attr(1, 0, &open_dot), &attr(3, 12, &stroke_seg0)]), 1, 0);
    let ch = vector_records::decode_chunk(&p_dot, 1, &mut Reading::default()).unwrap();
    assert_eq!(vector_records::encode_chunk(&ch), p_dot);

    let two_closed_dots = unhex("02 01 01 00 00 00 01 01 00 80 04 00");
    let knot_seg1 = unhex("01 01 05 00 00 80 3f");
    let stroke_seg1 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(12, 0, &knot_seg1)]), 0, 0);
    let p_closed = rec(1, &cat(&[&attr(1, 0, &two_closed_dots), &attr(3, 12, &stroke_seg1)]), 1, 0);
    let ch2 = vector_records::decode_chunk(&p_closed, 1, &mut Reading::default()).unwrap();
    assert_eq!(vector_records::encode_chunk(&ch2), p_closed);

    let knot_seg2 = unhex("01 02 05 00 00 80 3f");
    let stroke_seg2 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(12, 0, &knot_seg2)]), 0, 0);
    let p_closed_bad = rec(1, &cat(&[&attr(1, 0, &two_closed_dots), &attr(3, 12, &stroke_seg2)]), 1, 0);
    assert!(matches!(vector_records::decode_chunk(&p_closed_bad, 1, &mut Reading::default()), Err(DecodeError::Invalid(_))));

    let two_open_dots = unhex("02 01 00 00 00 00 01 00 00 80 04 00");
    let p_open_seg0 = rec(1, &cat(&[&attr(1, 0, &two_open_dots), &attr(3, 12, &stroke_seg0)]), 1, 0);
    assert!(vector_records::decode_chunk(&p_open_seg0, 1, &mut Reading::default()).is_ok());
    let p_open_seg1 = rec(1, &cat(&[&attr(1, 0, &two_open_dots), &attr(3, 12, &stroke_seg1)]), 1, 0);
    assert!(matches!(vector_records::decode_chunk(&p_open_seg1, 1, &mut Reading::default()), Err(DecodeError::Invalid(_))));
}

#[test]
fn review5_f19_unaddressable_s7_rows_excluded_from_combination_tests() {
    let base_abc = with_fields(&spec_s(), &[
        (1, 0, Some(b"ABC")),
        (5, 0, Some(&seq(&[&cat(&[&u(3), &u(0)])]))),
    ]);
    let s_pair = with_fields(&base_abc, &[
        (7, 0, Some(&seq(&[
            &cat(&[&u(1), &[0], &u(0), &u(3), &blob(&attr(1, 0, &u(2)))]),
            &cat(&[&u(2), &[0], &u(0), &u(1), &blob(&attr(1, 0, &u(2)))]),
        ]))),
        (9, 0, Some(&u(3))),
    ]);
    assert_eq!(check_story_outcome(&s_pair), (CheckOutcome::Settled, Some(31)));

    let s_pen = with_fields(&base_abc, &[
        (7, 0, Some(&seq(&[
            &cat(&[&u(1), &[2], &u(0), &u(4), &blob(b"")]),
            &cat(&[&u(2), &[2], &u(0), &u(1), &blob(b"")]),
        ]))),
        (9, 0, Some(&u(3))),
    ]);
    assert_eq!(check_story_outcome(&s_pen), (CheckOutcome::Settled, Some(31)));

    let s_treat = with_fields(&base_abc, &[
        (7, 0, Some(&seq(&[
            &cat(&[&u(1), &[1], &u(0), &u(2), &blob(b"")]),
            &cat(&[&u(2), &[1], &u(1), &u(3), &blob(b"")]),
        ]))),
        (9, 0, Some(&u(3))),
    ]);
    assert_eq!(check_story_outcome(&s_treat), (CheckOutcome::Settled, Some(31)));
}

#[test]
fn review5_f20_s7_u64_max_overflow_depth_65_is_picture() {
    let rows: Vec<Vec<u8>> = (1..=65u64).map(|m| cat(&[&u(m), &[1], &u(u64::MAX), &u(1), &blob(b"")])).collect();
    let refs: Vec<&[u8]> = rows.iter().map(Vec::as_slice).collect();
    let s = cat(&[
        &with_fields(&spec_s(), &[(7, 0, Some(&seq(&refs))), (9, 0, Some(&u(66)))]),
        &attr(31, 0, b""),
    ]);
    assert_eq!(check_story_outcome(&s), (CheckOutcome::Settled, Some(31)));
    let valid_rows: Vec<Vec<u8>> = (1..=65u64).map(|m| cat(&[&u(m), &[1], &u(0), &u(1), &blob(b"")])).collect();
    let valid_refs: Vec<&[u8]> = valid_rows.iter().map(Vec::as_slice).collect();
    let s65 = with_fields(&spec_s(), &[(7, 0, Some(&seq(&valid_refs))), (9, 0, Some(&u(66)))]);
    assert_eq!(check_story_outcome(&s65), (CheckOutcome::Settled, Some(6)));
}

#[test]
fn review5_f21_link_v17_chain_uninvertible_product_settles() {
    let op = cat(&[&[1], &u(0), &u(0)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    let f_area = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg]))]);
    let g_v17 = attr(17, 0, &q(&[1e-200, 0., 0., 1., 0., 0.]));
    let chunk_bytes = cat(&[
        &rec(1, &attr(1, 0, &vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.))), 2, 0),
        &rec(8, &g_v17, 3, 4),
        &rec(8, &g_v17, 4, 4),
        &rec(5, &cat(&[
            &attr(15, 8, &u(0)),
            &attr(16, 8, &u(1)),
            &attr(18, 0, &f_area),
            &attr(22, 4, &u(2)),
        ]), 1, 0),
        &[0],
        &[0],
    ]);
    let chunk = vector_records::decode_chunk(&chunk_bytes, 6, &mut Reading::slots(2)).unwrap();
    let mut chunks = vec![Resource::from(Arc::new(chunk))];
    let slots: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]);
    resolve_vector_texts(&mut chunks, &slots).unwrap();
    let t = chunks[0].records().iter().find_map(|r| r.text()).unwrap();
    assert!(t.state.is_settled());
}

#[test]
fn review5_f22_settled_scale_mismatch_does_not_block_other_grow_owner() {
    let p_geo = rect_geo(0., 0., 20., 20.);
    let p = PathItem::new(ItemId(3), Arc::new(p_geo.clone()), Arc::new(Style::default()));
    let fp = vector_records::fingerprint(&p);
    let recipe = BalloonRecipe {
        next_key: 2,
        bodies: Box::from([BalloonBody { key: 1, frame: [0., 0., 20., 20.], rotation: 0., pin: [10., 10.], scale: 1., kind: BalloonBodyKind::Ellipse }]),
        tails: Box::default(),
    };
    let v14 = encode_balloon(&recipe, fp);
    let op = cat(&[&[1], &u(0), &u(1)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    let f_grow = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg])), &attr(12, 0, &cat(&[&[1], &q(&[1., 2.])]))]);
    let r_1 = spec_r();
    let r_2 = with_fields(&spec_r(), &[(10, 0, Some(&q(&[2.])))]);
    let chunk_bytes = cat(&[
        &rec(1, &cat(&[&attr(1, 0, &vector_records::encode_geometry(&p_geo)), &attr(14, 1, &v14)]), 3, 0),
        &rec(5, &cat(&[&attr(15, 8, &u(0)), &attr(16, 8, &u(1)), &attr(18, 0, &f_grow), &attr(22, 4, &u(3))]), 1, 0),
        &rec(5, &cat(&[&attr(15, 8, &u(0)), &attr(16, 8, &u(2)), &attr(18, 0, &f_grow), &attr(22, 4, &u(3))]), 2, 0),
    ]);
    let chunk = vector_records::decode_chunk(&chunk_bytes, 3, &mut Reading::slots(3)).unwrap();
    let mut chunks = vec![Resource::from(Arc::new(chunk))];
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(Resource::from(spec_s())),
        Slot::TextResult(Resource::from(r_1)),
        Slot::TextResult(Resource::from(r_2)),
    ]);
    resolve_vector_texts(&mut chunks, &slots).unwrap();
    let t1 = chunks[0].records()[1].text().unwrap();
    let t2 = chunks[0].records()[2].text().unwrap();
    assert!(!t1.state.is_settled());
    assert!(t2.state.is_settled());
}

#[test]
fn review5_f23_stale_v14_kinds_1_to_4_retained_on_rebuild() {
    let rg = vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.));
    let stale_v14 = cat(&[&[2], &q(&[0., 0., 10., 10., 0.]), &[0u8; 16]]);
    let bytes = rec(1, &cat(&[&attr(1, 0, &rg), &attr(14, 1, &stale_v14)]), 1, 0);
    let ch = vector_records::decode_chunk(&bytes, 1, &mut Reading::default()).unwrap();
    let p = ch.records()[0].path().unwrap();
    assert!(p.shape.is_none());
    assert!(p.unknown.as_ref().is_some_and(|u| u.iter().any(|prop| prop.tag == vector_records::LIVE_SHAPE && prop.value.as_ref() == stale_v14.as_slice())));
    assert_eq!(vector_records::encode_chunk(&ch), bytes);
}

#[test]
fn review6_f01_bad_s7_range_no_panic_and_r31_settles_playably() {
    let bad_pair_list = seq(&[&cat(&[&u(1), &blob(b"x")]), &cat(&[&u(u64::MAX - 1), &blob(b"")])]);
    let bad_mark = cat(&[&u(1), &[5], &u(1), &u(u64::MAX), &blob(&attr(1, 0, &bad_pair_list))]);
    let s_bytes = with_fields(&spec_s(), &[
        (1, 0, Some(b"AB")),
        (5, 0, Some(&seq(&[&cat(&[&u(2), &u(0)])]))),
        (7, 0, Some(&seq(&[&bad_mark]))),
        (9, 0, Some(&u(12))),
    ]);
    let frag = cat(&[&u(1), &u(1), &[1], &u(1), &u(0), &u(1), &q(&[0., 0., 1., 0., 16., 4.]), &u(0), &u(0)]);
    let r_base = with_fields(&spec_r(), &[
        (1, 0, Some(&cat(&[&u(0), &u(2)]))),
        (4, 0, Some(&seq(&[&frag]))),
        (5, 0, Some(&u(0))),
    ]);
    let r_settled = cat(&[&r_base, &unhex("e0 07 00")]);

    let mut st = CheckState::default();
    let s = decode_story(&s_bytes, 0, &mut st).unwrap();
    let f = decode_frame(&spec_f(), 0, &mut st).unwrap();
    let dec1 = decode_result(&r_base, &[], &[], s.as_ref(), f.as_ref(), &mut st).unwrap();
    assert_eq!(st.resolve(), CheckOutcome::Settled);
    assert_eq!(dec1.playback.mode(), ResultMode::SourceOutlines);

    let mut st2 = CheckState::default();
    let s2 = decode_story(&s_bytes, 0, &mut st2).unwrap();
    let f2 = decode_frame(&spec_f(), 0, &mut st2).unwrap();
    let dec2 = decode_result(&r_settled, &[], &[], s2.as_ref(), f2.as_ref(), &mut st2).unwrap();
    assert_eq!(st2.resolve(), CheckOutcome::Settled);
    assert_eq!(dec2.playback.mode(), ResultMode::SourceOutlines);

    let k5 = rec(5, &cat(&[&attr(15, 8, &u(0)), &attr(16, 8, &u(1)), &attr(18, 0, &spec_f())]), 1, 0);
    let ch = vector_records::decode_chunk(&k5, 1, &mut Reading::slots(2)).unwrap();
    let mut chunks_bad = vec![Resource::from(Arc::new(ch.clone()))];
    let slots_bad: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(s_bytes.clone())), Slot::TextResult(Resource::from(r_base))]);
    resolve_vector_texts(&mut chunks_bad, &slots_bad).unwrap();
    assert!(matches!(chunks_bad[0].records()[0].text().unwrap().state, TextState::Settled { playback: Some(_) }));

    let mut chunks_ok = vec![Resource::from(Arc::new(ch))];
    let slots_ok: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(s_bytes)), Slot::TextResult(Resource::from(r_settled))]);
    resolve_vector_texts(&mut chunks_ok, &slots_ok).unwrap();
    assert!(matches!(chunks_ok[0].records()[0].text().unwrap().state, TextState::Settled { playback: Some(_) }));
}

#[test]
fn review6_f02_bare_unknown_ignorable_parent_in_v7_stays_opaque() {
    let rg = vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.));
    let bare = unhex("b5 0c 00 00");
    let p_bare = rec(1, &cat(&[&attr(1, 0, &rg), &attr(3, 12, &rec(2, &attr(7, 12, &bare), 0, 0))]), 1, 0);
    let ch = vector_records::decode_chunk(&p_bare, 1, &mut Reading::default()).unwrap();
    assert_eq!(vector_records::encode_chunk(&ch), p_bare);

    let with_end = unhex("b5 0c 00 00 00");
    let p_end = rec(1, &cat(&[&attr(1, 0, &rg), &attr(3, 12, &rec(2, &attr(7, 12, &with_end), 0, 0))]), 1, 0);
    assert!(matches!(vector_records::decode_chunk(&p_end, 1, &mut Reading::default()), Err(DecodeError::Invalid(_))));

    let with_child = unhex("b5 0c 00 00 c0 0c 00 00 00");
    let p_child = rec(1, &cat(&[&attr(1, 0, &rg), &attr(3, 12, &rec(2, &attr(7, 12, &with_child), 0, 0))]), 1, 0);
    assert!(matches!(vector_records::decode_chunk(&p_child, 1, &mut Reading::default()), Err(DecodeError::Invalid(_))));
}

#[test]
fn review6_f05_independent_r_indices_beat_picture() {
    let bad_r6 = cat(&[&[1, 0, 1], &h(0.), &h(0.), &[1, 2]]);
    let r7_out1 = cat(&[&u(1), &[0, 0], &q(&[1., 0., 0., 1., 0., 0.])]);
    let r_a = with_fields(&spec_r(), &[(6, 0, Some(&bad_r6)), (7, 0, Some(&seq(&[&r7_out1])))]);
    let mut st = CheckState::default();
    let err_a = decode_result(&r_a, &[], &[], None, None, &mut st).unwrap_err();
    assert_eq!((err_a.outcome, err_a.rule), (CheckOutcome::Picture, 56));

    let mut huge_r9 = u(MAX_LIST as u64 + 1);
    huge_r9.resize(huge_r9.len() + (MAX_LIST + 1) * 2, 0);
    let draw_bad_inst = draw_op(0, &cat(&[&cov(&[(0, 1)]), &blob(&black_fill())]));
    let r_b = with_fields(&spec_r(), &[(8, 0, Some(&seq(&[&draw_bad_inst]))), (9, 0, Some(&huge_r9))]);
    let mut st_b = CheckState::default();
    let err_b = decode_result(&r_b, &[], &[], None, None, &mut st_b).unwrap_err();
    assert_eq!((err_b.outcome, err_b.rule), (CheckOutcome::Invalid, 50));

    let draw_bad_img = draw_op(0, &cat(&[&cov(&[(1, 1)]), &blob(&black_fill())]));
    let r_c = with_fields(&spec_r(), &[(8, 0, Some(&seq(&[&draw_bad_img]))), (9, 0, Some(&huge_r9))]);
    let mut st_c = CheckState::default();
    let err_c = decode_result(&r_c, &[], &[], None, None, &mut st_c).unwrap_err();
    assert_eq!((err_c.outcome, err_c.rule), (CheckOutcome::Invalid, 57));
}

#[test]
fn review6_f06_all_four_unresolved_address_cases() {
    let run = |sb: &[u8], fb: &[u8], rb: &[u8]| -> (CheckOutcome, Option<u8>) {
        let mut st = CheckState::default();
        let s = decode_story(sb, 0, &mut st).unwrap();
        let f = decode_frame(fb, 0, &mut st).unwrap();
        let _ = decode_result(rb, &[], &[], s.as_ref(), f.as_ref(), &mut st).unwrap();
        (st.resolve(), st.primary.map(|e| e.rule))
    };
    let frag_aux = |mark: u64| cat(&[&u(0), &u(1), &[1], &u(mark), &u(0), &u(1), &q(&[0., 0., 1., 0., 16., 4.]), &u(0), &u(0)]);
    let frag_base = |row: u64, reg: u64| cat(&[&u(0), &u(1), &[0], &q(&[0., 0., 1., 0., 16., 4.]), &u(row), &u(reg)]);

    let m_broken = cat(&[&u(1), &[5], &u(0), &u(1), &blob(&attr(1, 0, &seq(&[&cat(&[&u(2), &blob(b"x")])])))]);
    let s1 = with_fields(&spec_s(), &[(7, 0, Some(&seq(&[&m_broken]))), (9, 0, Some(&u(2)))]);
    let r1 = with_fields(&spec_r(), &[(4, 0, Some(&seq(&[&frag_aux(1)])))]);
    assert_eq!(run(&s1, &spec_f(), &r1), (CheckOutcome::Settled, Some(31)));

    let m_read = cat(&[&u(1), &[5], &u(0), &u(1), &blob(&attr(1, 0, &seq(&[&cat(&[&u(1), &blob(b"x")])])))]);
    let m_treat = cat(&[&u(1), &[1], &u(0), &u(1), &blob(b"")]);
    let s2a = with_fields(&spec_s(), &[(7, 0, Some(&seq(&[&m_read, &m_treat]))), (9, 0, Some(&u(2)))]);
    let s2b = with_fields(&spec_s(), &[(7, 0, Some(&seq(&[&m_treat, &m_read]))), (9, 0, Some(&u(2)))]);
    assert_eq!(run(&s2a, &spec_f(), &r1), (CheckOutcome::Settled, Some(32)));
    assert_eq!(run(&s2b, &spec_f(), &r1), (CheckOutcome::Settled, Some(32)));

    let cl_aux99 = cat(&[&u(0), &u(0), &u(1), &[1], &u(99), &u(0), &u(0), &[0, 0], &q(&[0., 0., 1., 0.]), &u(0)]);
    let cl_base = cat(&[&u(0), &u(0), &u(1), &[0, 0, 0], &q(&[0., 0., 1., 0.]), &u(0)]);
    let r3a = with_fields(&spec_r(), &[(4, 0, Some(&seq(&[&frag_base(0, 0)]))), (5, 0, Some(&seq(&[&cl_aux99])))]);
    let r3b = with_fields(&spec_r(), &[(4, 0, Some(&seq(&[&frag_aux(99)]))), (5, 0, Some(&seq(&[&cl_base])))]);
    assert_eq!(run(&spec_s(), &spec_f(), &r3a), (CheckOutcome::Settled, Some(47)));
    assert_eq!(run(&spec_s(), &spec_f(), &r3b), (CheckOutcome::Settled, Some(47)));

    let owned_op = cat(&[&[0], &vector_records::encode_geometry(&rect_geo(0., 0., 20., 20.)), &[0], &q(&[1., 0., 0., 1., 0., 0.])]);
    let reg0 = cat(&[&seq(&[&owned_op]), &[1], &q(&[0.])]);
    let f_area_1 = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg0]))]);
    let r4 = with_fields(&spec_r(), &[(4, 0, Some(&seq(&[&frag_base(0, 1), &frag_base(1, 0)])))]);
    assert_eq!(run(&spec_s(), &f_area_1, &r4), (CheckOutcome::Settled, Some(47)));
}

#[test]
fn review6_f07_tangent_binary64_boundary() {
    let check_tan = |tx: f64, ty: f64| -> CheckOutcome {
        let frag = cat(&[&u(0), &u(1), &[0], &q(&[0., 0., tx, ty, 16., 4.]), &u(0), &u(0)]);
        let rb = with_fields(&spec_r(), &[(4, 0, Some(&seq(&[&frag])))]);
        let mut st = CheckState::default();
        let _ = decode_result(&rb, &[], &[], None, None, &mut st).unwrap();
        st.resolve()
    };
    assert_eq!(check_tan(0.9999991799996638, 0.0008), CheckOutcome::Settled);
    assert_eq!(check_tan(0.9999976949973435, 0.0019), CheckOutcome::Fine);
}

#[test]
fn review6_f09_single_mode_field_from_stamp() {
    let r_mode2 = with_fields(&spec_r(), &[(2, 0, Some(&[2, 0, 0, 0, 0]))]);
    let mut st = CheckState::default();
    let mut res = (*decode_result(&r_mode2, &[], &[], None, None, &mut st).unwrap().full.unwrap()).clone();
    assert_eq!(res.mode(), ResultMode::SourcePixels);
    assert_eq!(res.playback.mode(), ResultMode::SourcePixels);
    res.playback.stamp.mode = ResultMode::SourceOutlines;
    assert_eq!(res.mode(), ResultMode::SourceOutlines);
    assert_eq!(res.playback.mode(), ResultMode::SourceOutlines);
    let reencoded = encode_result(&res);
    let mut st2 = CheckState::default();
    let dec2 = decode_result(&reencoded, &[], &[], None, None, &mut st2).unwrap();
    assert_eq!(dec2.playback.mode(), ResultMode::SourceOutlines);
    assert_eq!(dec2.full.as_ref().unwrap().mode(), ResultMode::SourceOutlines);
}

#[test]
fn review6_f10_encode_result_filters_stale_and_duplicate_r11_hints() {
    let digest = [0x44u8; 32];
    let make_face = |idx: u64| {
        let mut d = FontDescriptor::new(vec!["Test".into()]);
        d.digest = Some(digest);
        d.face = Some(idx);
        ActualFace { descriptor: d, axes: Box::default(), synthesis: 0, reason: MatchReason::Exact }
    };
    let hint0 = FaceHint {
        digest, face: 0, axes: Box::default(), class: FamilyClass::Sans, x_height: Some(0.5), scripts: Box::from([Tag4(*b"Latn")]),
    };
    let mut st = CheckState::default();
    let mut base = (*decode_result(&spec_r(), &[], &[], None, None, &mut st).unwrap().full.unwrap()).clone();
    base.faces = Box::from([make_face(0), make_face(1)]);
    base.hints = Box::from([hint0.clone()]);

    let mut stale = base.clone();
    stale.faces = Box::from([make_face(1)]);
    let enc_stale = encode_result(&stale);
    let mut st_s = CheckState::default();
    let dec_stale = decode_result(&enc_stale, &[], &[], None, None, &mut st_s).unwrap().full.unwrap();
    assert_eq!(st_s.resolve(), CheckOutcome::Fine);
    assert!(dec_stale.hints.is_empty());

    let mut dup = base;
    dup.hints = Box::from([hint0.clone(), hint0]);
    let enc_dup = encode_result(&dup);
    let mut st_d = CheckState::default();
    let dec_dup = decode_result(&enc_dup, &[], &[], None, None, &mut st_d).unwrap().full.unwrap();
    assert_eq!(st_d.resolve(), CheckOutcome::Fine);
    assert_eq!(dec_dup.hints.len(), 1);
    assert_eq!(dec_dup.hints[0].face, 0);
}

#[test]
fn review7_f01_undo_add_link_and_atomic_unlink_delete_via_editor() {
    let sb = spec_s();
    let rb = spec_r();
    let point_fb = attr(1, 0, &[0]);
    let op = cat(&[&[1], &u(0), &u(0)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    let area_fb = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg]))]);

    let mut st = CheckState::default();
    let story = Arc::new(decode_story(&sb, 0, &mut st).unwrap().unwrap());
    let point_frame = Arc::new(decode_frame(&point_fb, 0, &mut st).unwrap().unwrap());
    let area_frame = Arc::new(decode_frame(&area_fb, 1, &mut st).unwrap().unwrap());
    decode_result(&rb, &[], &[], Some(&story), Some(&point_frame), &mut st).unwrap().full.unwrap();
    decode_result(&rb, &[], &[], Some(&story), Some(&area_frame), &mut st).unwrap().full.unwrap();

    let story_slot = Slot::TextStory(Resource::from(sb));
    let slots: Arc<[Slot]> = Arc::from([story_slot.clone(), Slot::TextResult(Resource::from(rb.clone()))]);
    let t_unlinked = TextItem::new(ItemId(1), 0, 1, point_fb.into());
    let mut t_linked = TextItem::new(ItemId(1), 0, 1, area_fb.into());
    t_linked.links = Box::from([ItemId(2)]);
    let p_balloon = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 40., 20.)), Arc::new(Style::default()));

    let vo_start = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_unlinked.clone()))]).chunks().to_vec(),
        slots.clone(),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();

    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (layer, create_edit) = ed.document().create_vector_layer_edit("BalloonText", vo_start.clone(), None, 0).unwrap();
    ed.perform(create_edit).unwrap();

    let vo_linked = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_linked.clone())), Record::Path(p_balloon.clone())]).chunks().to_vec(),
        Arc::from([story_slot.clone(), Slot::TextResult(Resource::from(rb.clone()))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let link_edit = ed.document().vector_object_edit(layer, vo_linked.clone()).unwrap();
    ed.perform(link_edit).unwrap();
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 2);

    assert!(ed.undo().unwrap());
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 1);
    assert!(ed.document().scene().vector_layer(layer).unwrap().records().next().unwrap().1.text().unwrap().links.is_empty());

    assert!(ed.redo().unwrap());
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 2);
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().records().next().unwrap().1.text().unwrap().links.as_ref(), &[ItemId(2)]);

    let vo_unlinked = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_unlinked))]).chunks().to_vec(),
        Arc::from([story_slot, Slot::TextResult(Resource::from(rb))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let unlink_edit = ed.document().vector_object_edit(layer, vo_unlinked).unwrap();
    ed.perform(unlink_edit).unwrap();
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 1);

    assert!(ed.undo().unwrap());
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 2);
    assert!(ed.redo().unwrap());
    assert_eq!(ed.document().scene().vector_layer(layer).unwrap().record_count(), 1);

    let mut t_settled = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_settled.links = Box::from([ItemId(2)]);
    let vo_settled = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_settled)), Record::Path(p_balloon)]).chunks().to_vec(),
        slots.clone(),
    );
    let vo_settled_drop = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        slots,
    );
    assert!(vo_settled_drop.validate_changed(&vo_settled).is_err());
}

#[test]
fn review7_f04_locked_slot_object_survives_deleting_target_layer() {
    let mut ed = worked_text_editor();
    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()),
    ))]);
    let (_, edit) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(edit).unwrap();
    let base = save_editor(&ed);

    let mut target_paint_id = PortableId::random();
    let with_obj_slot = rewrite_package(&base, |manifest, pack| {
        target_paint_id = manifest["objects"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.paint-source/2").unwrap()["id"].as_str().unwrap().parse().unwrap();
        let extra_res = append_pack_resource(manifest, pack, "future.res/1", "raw", json!({}), b"extra");
        let ref_res = append_pack_resource(manifest, pack, "future.ref/1", "raw", json!({"ref": extra_res}), b"r");
        let vec_obj = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1" && r["data"].get("fallback").is_some()).unwrap();
        let slots_arr = vec_obj["data"]["slots"].as_array_mut().unwrap();
        slots_arr.push(json!({"ref": target_paint_id}));
        slots_arr.push(json!({"ref": ref_res}));
    });

    assert!(matches!(open_outcome(with_obj_slot), super::codec::OpenOutcome::Preserved { .. }));
}

#[test]
fn review7_f02_has_item_refs_flag_and_no_transition_cache_poisoning() {
    use crate::authored::vector::{IGNORABLE, OpaqueRecord};
    let grad = Arc::new(Gradient {
        kind: GradientKind::Linear { start: [0., 0.], end: [10., 0.] },
        box_mode: GradientBox::Item,
        spread: GradientSpread::Pad,
        mix: GradientMix::Srgb,
        transform: Affine64::default(),
        stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
    });
    let mut p_grad_clip = PathItem::new(
        ItemId(1),
        Arc::new(rect_geo(0., 0., 10., 10.)),
        Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: grad, unknown: None }, unknown: None })])),
    );
    p_grad_clip.clip = Some(Arc::new((rect_geo(0., 0., 5., 5.), FillRule::NonZero)));
    let vo_grad = VectorObject::from_records(vec![Record::Path(p_grad_clip)]);
    assert!(vo_grad.chunks()[0].summary().newer_required);
    assert!(!vo_grad.chunks()[0].summary().has_protected);

    let vo_opaque_no_ref = VectorObject::from_records(vec![Record::Opaque(OpaqueRecord {
        kind: vector_records::kind_word(30) | IGNORABLE,
        id: 2,
        properties: Arc::default(),
    })]);
    assert!(!vo_opaque_no_ref.chunks()[0].summary().has_protected);

    let mut prop = Vec::new();
    vector_records::put_varuint(&mut prop, vector_records::tag_word(40, IGNORABLE, vector_records::ValueClass::Items));
    vector_records::put_varuint(&mut prop, 1);
    prop.push(1);
    let vo_opaque_ref = VectorObject::from_records(vec![Record::Opaque(OpaqueRecord {
        kind: vector_records::kind_word(30) | IGNORABLE,
        id: 2,
        properties: prop.into(),
    })]);
    assert!(vo_opaque_ref.chunks()[0].summary().has_protected);

    let slots: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]);
    let mut t = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t.links = Box::from([ItemId(2)]);
    let p_a = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 20., 20.)), Arc::new(Style::default()));
    let p_b = PathItem::new(ItemId(2), Arc::new(rect_geo(5., 5., 20., 20.)), Arc::new(Style::default()));

    let vo_before = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t.clone())), Record::Path(p_a)]).chunks().to_vec(),
        slots.clone(),
    );
    assert!(vo_before.chunks()[0].summary().has_protected);
    vo_before.validate().unwrap();

    let vo_after_fresh = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t.clone())), Record::Path(p_b.clone())]).chunks().to_vec(),
        slots.clone(),
    );
    assert!(vo_after_fresh.validate_changed(&vo_before).is_ok());

    let vo_after_removed = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t))]).chunks().to_vec(),
        slots,
    );
    assert!(vo_after_removed.validate_changed(&vo_before).is_err());
}

#[test]
fn review7_f03_deep_60_group_tree_links_and_grouping_protection() {
    let op = cat(&[&[1], &u(0), &u(0)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    let area_fb = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg]))]);
    let slots: Arc<[Slot]> = Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]);

    let build_deep = |bend_leaf_group: bool, extra_wrap_path: bool| -> VectorObject {
        let mut recs = Vec::new();
        for i in 0..30u64 {
            let mut g = GroupItem::new(ItemId(100 + i));
            g.placement = Affine64([1., 0., 0., 1., 1., 0.]);
            recs.push(Record::Group(g));
        }
        for i in 0..30u64 {
            let mut g = GroupItem::new(ItemId(200 + i));
            g.placement = Affine64([1., 0., 0., 1., 0., 1.]);
            if bend_leaf_group && i == 29 {
                g.steps = Some(Arc::new(StepList::new(vec![
                    StepEntry::Map { op: Arc::new(StepOp::Bend { style: 0, vertical: false, bend: 0., hd: 0., vd: 0., rect: [0., 0., 10., 10.] }), unknown: None },
                    StepEntry::Contents { unknown: None },
                ])));
            }
            recs.push(Record::Group(g));
        }
        let mut t = TextItem::new(ItemId(1), 0, 1, area_fb.clone().into());
        t.links = Box::from([ItemId(2)]);
        recs.push(Record::Text(Box::new(t)));
        for _ in 0..30 { recs.push(Record::End); }
        for i in 0..29u64 {
            let mut g = GroupItem::new(ItemId(300 + i));
            g.placement = Affine64([1., 0., 0., 1., 2., 0.]);
            recs.push(Record::Group(g));
        }
        if extra_wrap_path {
            recs.push(Record::Group(GroupItem::new(ItemId(399))));
        }
        recs.push(Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 30., 20.)), Arc::new(Style::default()))));
        if extra_wrap_path {
            recs.push(Record::End);
        }
        for _ in 0..29 { recs.push(Record::End); }
        for _ in 0..30 { recs.push(Record::End); }
        VectorObject::with_slots(VectorObject::from_records(recs).chunks().to_vec(), slots.clone())
    };

    let affine_vo = build_deep(false, false);
    let mut chunks = affine_vo.chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut chunks, &slots).unwrap();
    let resolved_affine = VectorObject::with_slots(chunks, slots.clone());
    resolved_affine.validate().unwrap();
    let t_pos = resolved_affine.find(ItemId(1)).unwrap();
    assert!(!resolved_affine.record(t_pos).unwrap().text().unwrap().state.is_settled());

    let reparented = build_deep(false, true);
    let mut rep_chunks = reparented.chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut rep_chunks, &slots).unwrap();
    let resolved_reparented = VectorObject::with_slots(rep_chunks, slots.clone());
    assert!(resolved_reparented.validate_changed(&resolved_affine).is_ok());

    let bent_vo = build_deep(true, false);
    let mut bent_chunks = bent_vo.chunks().to_vec();
    super::text_frame::resolve_vector_texts(&mut bent_chunks, &slots).unwrap();
    let resolved_bent = VectorObject::with_slots(bent_chunks, slots);
    let bt_pos = resolved_bent.find(ItemId(1)).unwrap();
    assert!(resolved_bent.record(bt_pos).unwrap().text().unwrap().state.is_settled());
}



#[test]
fn review8_f01_slot_with_outgoing_ref_or_non_image_object_preserves_artwork() {
    let base = save_editor(&worked_text_editor());
    let with_indirect_image = rewrite_package(&base, |manifest, pack| {
        let img = manifest["objects"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.image/1").unwrap().clone();
        let x_id = PortableId::random();
        let mut x_img = img;
        x_img["id"] = json!(x_id);
        manifest["objects"].as_array_mut().unwrap().push(x_img);
        let fut = append_pack_resource(manifest, pack, "future.resource/1", "raw", json!({"ref": x_id}), &[1]);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": fut}));
    });
    assert!(matches!(open_outcome(with_indirect_image), super::codec::OpenOutcome::Preserved { .. }));

    let with_paint_slot = rewrite_package(&base, |manifest, _| {
        let paint_id = manifest["objects"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.paint-source/2").unwrap()["id"].clone();
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": paint_id}));
    });
    assert!(matches!(open_outcome(with_paint_slot), super::codec::OpenOutcome::Preserved { .. }));
}

#[test]
fn review8_f02_released_pictures_and_rules_1_2_3_4() {
    let dot_v1 = unhex("01 01 00 00 00 00");
    let dot_v2_v4 = rec(1, &cat(&[&attr(1, 0, &dot_v1), &attr(2, 0, &[2]), &attr(4, 0, &[2])]), 1, 0);
    let bad_v12 = cat(&[&unhex("01 00 08"), &h(1.0)]);
    let stroke_v12 = rec(3, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(12, 0, &bad_v12)]), 0, 0);
    let dot_v12 = rec(1, &cat(&[&attr(1, 0, &dot_v1), &attr(3, 12, &stroke_v12)]), 1, 0);

    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()),
    ))]);
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let plain_base = save_editor(&ed);
    let text_base = save_editor(&worked_text_editor());

    for raw in [&dot_v2_v4, &dot_v12] {
        let no_fb = rewrite_package(&plain_base, |manifest, pack| {
            let chunk_id = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), raw);
            let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
                .find(|r| r["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["items"] = json!([{"ref": chunk_id}]);
            vo["data"]["next_item"] = json!("2");
        });
        assert!(matches!(open_outcome(no_fb), super::codec::OpenOutcome::Preserved { .. }));

        let with_fb = rewrite_package(&text_base, |manifest, pack| {
            let chunk_id = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), raw);
            let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
                .find(|r| r["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["items"] = json!([{"ref": chunk_id}]);
            vo["data"]["next_item"] = json!("2");
            vo["data"].as_object_mut().unwrap().remove("slots");
        });
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(with_fb) else {
            panic!("vector with fallback must open locked");
        };
        assert_eq!(artwork.objects.iter().count(), 1);
        assert_eq!(artwork.vectors.iter().count(), 0);
        let resaved = save_editor(&crate::Editor::new(crate::Document::from_artwork(artwork).unwrap()));
        let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(resaved) else {
            panic!("resaved locked vector must reopen");
        };
        assert_eq!(reopened.objects.iter().count(), 1);
    }

    let r_bad_inst = with_fields(&spec_r(), &[(8, 0, Some(&seq(&[&draw_op(0, &cat(&[&cov(&[(0, 99)]), &blob(&black_fill())]))])))]);
    let with_bad_r = rewrite_package(&text_base, |manifest, pack| {
        let r_id = append_pack_resource(manifest, pack, "capy.text-result/1", "raw", json!({}), &r_bad_inst);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][1] = json!({"ref": r_id});
    });
    let super::codec::OpenOutcome::Candidate { artwork: locked_r, .. } = open_outcome(with_bad_r) else {
        panic!("R Invalid with fallback must lock only that vector");
    };
    assert_eq!(locked_r.objects.iter().count(), 1);
    assert_eq!(locked_r.vectors.iter().count(), 0);
    let locked_r_items: Vec<Vec<u8>> = locked_r.objects.iter().next().unwrap().2.vector.as_ref().unwrap().0.iter().map(|(_, b)| b.to_vec()).collect();
    let resaved_r = save_editor(&crate::Editor::new(crate::Document::from_artwork(locked_r).unwrap()));
    let super::codec::OpenOutcome::Candidate { artwork: reopened_r, .. } = open_outcome(resaved_r) else {
        panic!("resaved locked R vector must reopen");
    };
    let reopened_r_items: Vec<Vec<u8>> = reopened_r.objects.iter().next().unwrap().2.vector.as_ref().unwrap().0.iter().map(|(_, b)| b.to_vec()).collect();
    assert_eq!(reopened_r_items, locked_r_items);

    let with_broken_fb = rewrite_package(&text_base, |manifest, _| {
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["fallback"]["affine"] = json!([0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
    });
    assert!(matches!(open_outcome(with_broken_fb), super::codec::OpenOutcome::Failure { .. }));

    let with_bad_s_framing = rewrite_package(&text_base, |manifest, pack| {
        let bad_s = append_pack_resource(manifest, pack, "capy.text-story/1", "raw", json!({}), &[0xff, 0xff]);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][0] = json!({"ref": bad_s});
    });
    let super::codec::OpenOutcome::Candidate { artwork: settled_s, .. } = open_outcome(with_bad_s_framing) else {
        panic!("S framing fault must settle only that text");
    };
    assert_eq!(settled_s.vectors.iter().count(), 1);
    let vec_obj = settled_s.vectors.iter().next().unwrap().2;
    assert!(vec_obj.records().next().unwrap().1.text().unwrap().state.is_settled());
    let Slot::TextStory(s_before) = &vec_obj.slots()[0] else { panic!("expected story slot"); };
    assert_eq!(s_before.as_ref(), &[0xff, 0xff]);
    let resaved_s = save_editor(&crate::Editor::new(crate::Document::from_artwork(settled_s).unwrap()));
    let super::codec::OpenOutcome::Candidate { artwork: reopened_s, .. } = open_outcome(resaved_s) else {
        panic!("resaved settled text must reopen");
    };
    let reopened_vo = reopened_s.vectors.iter().next().unwrap().2;
    assert!(reopened_vo.records().next().unwrap().1.text().unwrap().state.is_settled());
    let Slot::TextStory(s_after) = &reopened_vo.slots()[0] else { panic!("expected story slot"); };
    assert_eq!(s_after.as_ref(), &[0xff, 0xff]);
}

#[test]
fn review8_f03_released_nonzero_paint_ids_in_path_open_editable_and_write_zero() {
    let dot_v1 = unhex("01 01 00 00 00 00");
    let fill_id1 = rec(2, &attr(7, 12, &color_rec(0., 0., 0., 1.)), 1, 0);
    let path_k2 = rec(1, &cat(&[&attr(1, 0, &dot_v1), &attr(3, 12, &fill_id1)]), 1, 0);
    let color_id2 = rec(4, &attr(13, 0, &color18(0., 0., 0., 1.)), 2, 0);
    let fill_k4 = rec(2, &attr(7, 12, &color_id2), 0, 0);
    let path_k4 = rec(1, &cat(&[&attr(1, 0, &dot_v1), &attr(3, 12, &fill_k4)]), 1, 0);

    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()),
    ))]);
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let plain_base = save_editor(&ed);

    for (raw, next_id) in [(&path_k2, "2"), (&path_k4, "3")] {
        let pkg = rewrite_package(&plain_base, |manifest, pack| {
            let chunk_id = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), raw);
            let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
                .find(|r| r["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["items"] = json!([{"ref": chunk_id}]);
            vo["data"]["next_item"] = json!(next_id);
        });
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else {
            panic!("released nonzero paint ID in Path must open editable");
        };
        assert_eq!(artwork.vectors.iter().count(), 1);
        let vo = artwork.vectors.iter().next().unwrap().2;
        let rebuilt = vector_records::encode_chunk(vo.chunks()[0].as_ref());
        let expected_clean = rec(1, &cat(&[&attr(1, 0, &dot_v1), &attr(3, 12, &black_fill())]), 1, 0);
        assert_eq!(rebuilt, expected_clean);
    }
}

#[test]
fn review8_f04_settled_text_rule7_freezes_bindings_slots_and_balloon_body_keys() {
    let img_a = test_img();
    let img_b = Image::new(crate::color::source::rgba8_source([4, 4], |_, _| [10, 20, 30, 255]));
    let s_settled = cat(&[&spec_s(), &attr(31, 0, &[0])]);
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(Resource::from(s_settled.clone())),
        Slot::TextResult(Resource::from(spec_r())),
        Slot::Image(img_a.clone()),
        Slot::Image(img_b.clone()),
    ]);
    let balloon_2 = BalloonRecipe {
        next_key: 3,
        bodies: Box::from([
            BalloonBody { key: 1, frame: [0., 0., 20., 20.], rotation: 0., pin: [10., 10.], scale: 1., kind: BalloonBodyKind::Ellipse },
            BalloonBody { key: 2, frame: [25., 0., 20., 20.], rotation: 0., pin: [35., 10.], scale: 1., kind: BalloonBodyKind::Ellipse },
        ]),
        tails: Box::default(),
    };
    let balloon_1 = BalloonRecipe {
        next_key: 3,
        bodies: Box::from([balloon_2.bodies[1].clone()]),
        tails: Box::default(),
    };

    let mut p2 = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 40., 20.)), Arc::new(Style::default()));
    p2.balloon = Some(Arc::new(balloon_2.clone()));
    let p3 = PathItem::new(ItemId(3), Arc::new(rect_geo(50., 0., 20., 20.)), Arc::new(Style::default()));
    let g4 = GroupItem::new(ItemId(4));
    let mut t1 = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t1.media = Box::from([2]);
    t1.links = Box::from([ItemId(2)]);

    let base = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Text(Box::new(t1.clone())),
            Record::Group(g4.clone()),
            Record::Path(p2.clone()),
            Record::End,
            Record::Path(p3.clone()),
        ]).chunks().to_vec(),
        slots.clone(),
    );
    base.validate().unwrap();

    let mut g4_moved = g4.clone();
    g4_moved.placement = Affine64([1., 0., 0., 1., 20., 0.]);
    let moved_group = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Text(Box::new(t1.clone())),
            Record::Group(g4_moved),
            Record::Path(p2.clone()),
            Record::End,
            Record::Path(p3.clone()),
        ]).chunks().to_vec(),
        slots.clone(),
    );
    assert!(moved_group.validate_changed(&base).is_ok());

    let mut p2_moved = p2.transformed(Affine64([1., 0., 0., 1., 10., 0.]), false).unwrap();
    p2_moved.balloon = Some(Arc::new(balloon_2));
    let moved_path = base.with_paths([(base.find(ItemId(2)).unwrap(), p2_moved)]).unwrap();
    assert!(moved_path.validate_changed(&base).is_ok());

    let del_target = base.replace([(base.find(ItemId(2)).unwrap(), None)]);
    assert!(del_target.validate_changed(&base).is_err());

    let mut p2_lost_body = p2.clone();
    p2_lost_body.balloon = Some(Arc::new(balloon_1));
    let lost_body = base.with_paths([(base.find(ItemId(2)).unwrap(), p2_lost_body)]).unwrap();
    assert!(lost_body.validate_changed(&base).is_err());

    let mut p2_no_balloon = p2.clone();
    p2_no_balloon.balloon = None;
    let lost_recipe = base.with_paths([(base.find(ItemId(2)).unwrap(), p2_no_balloon)]).unwrap();
    assert!(lost_recipe.validate_changed(&base).is_err());

    let mut t_v22_swap = t1.clone(); t_v22_swap.links = Box::from([ItemId(3)]);
    let mut t_v22_drop = t1.clone(); t_v22_drop.links = Box::default();
    let mut t_v19_swap = t1.clone(); t_v19_swap.media = Box::from([3]);
    let mut t_v18_edit = t1.clone(); t_v18_edit.frame_bytes = attr(1, 0, &[0]).into();
    for changed_t in [t_v22_swap, t_v22_drop, t_v19_swap, t_v18_edit] {
        let next = base.replace([(base.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(changed_t))))]);
        assert!(next.validate_changed(&base).is_err());
    }

    let mut t_nolink = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t_nolink.media = Box::from([2]);
    let nolink_base = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t_nolink.clone()))]).chunks().to_vec(),
        slots.clone(),
    );
    nolink_base.validate().unwrap();
    let repointed_slots: Arc<[Slot]> = Arc::from([
        slots[0].clone(),
        slots[1].clone(),
        Slot::Image(img_b),
        Slot::Image(img_a),
    ]);
    let nolink_repointed = VectorObject::with_slots(nolink_base.chunks().to_vec(), repointed_slots);
    assert!(nolink_repointed.validate_changed(&nolink_base).is_err());
}

#[test]
fn review8_f05_validate_nesting_counts_retained_nested_descents() {
    let make_nested_val = |n: usize| -> Vec<u8> {
        let mut v = Vec::with_capacity(n * 5);
        for _ in 0..n { v.extend_from_slice(&[0xc5, 0x0c, 0x00, 0x00]); }
        v.resize(v.len() + n, 0x00);
        v
    };
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(Resource::from(spec_s())),
        Slot::TextResult(Resource::from(spec_r())),
    ]);
    let tag_v99 = vector_records::tag_word(99, 1, vector_records::ValueClass::Nested);
    let make_text = |n: usize| -> TextItem {
        let mut t = TextItem::new(ItemId(1), 0, 1, spec_f().into());
        t.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty {
            tag: tag_v99,
            value: make_nested_val(n).into(),
        }]));
        t
    };

    let flat_63 = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(make_text(63)))]).chunks().to_vec(),
        slots.clone(),
    );
    assert!(flat_63.validate().is_ok());
    let grouped_63 = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Group(GroupItem::new(ItemId(2))),
            Record::Text(Box::new(make_text(63))),
            Record::End,
        ]).chunks().to_vec(),
        slots.clone(),
    );
    assert!(grouped_63.validate().is_err());
    assert!(grouped_63.validate_changed(&flat_63).is_err());

    let grouped_62 = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Group(GroupItem::new(ItemId(2))),
            Record::Text(Box::new(make_text(62))),
            Record::End,
        ]).chunks().to_vec(),
        slots,
    );
    assert!(grouped_62.validate().is_ok());
    assert!(grouped_62.validate_changed(&flat_63).is_ok());
}

#[test]
fn review8_f06_shared_chunk_checks_slot_bounds_per_owner() {
    let img0 = test_img();
    let img1 = Image::new(crate::color::source::rgba8_source([4, 4], |_, _| [5, 10, 15, 255]));
    let slot_tag = vector_records::tag_word(40, 1, vector_records::ValueClass::Slots);
    let mut p1 = PathItem::new(ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    p1.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty { tag: slot_tag, value: u(1).into() }]));
    let vo_a = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Path(p1)]).chunks().to_vec(),
        Arc::from([Slot::Image(img0.clone()), Slot::Image(img1)]),
    );
    let vo_b = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(20., 0., 10., 10.)), Arc::new(Style::default())))]).chunks().to_vec(),
        Arc::from([Slot::Image(img0)]),
    );
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e1) = ed.document().create_vector_layer_edit("A", vo_a, None, 0).unwrap();
    ed.perform(e1).unwrap();
    let (_, e2) = ed.document().create_vector_layer_edit("B", vo_b, None, 0).unwrap();
    ed.perform(e2).unwrap();
    let base = save_editor(&ed);

    let unsup_chunk = rec(1, &cat(&[&attr(1, 0, &vector_records::encode_geometry(&rect_geo(0., 0., 5., 5.))), &attr(2, 0, &[2])]), 2, 0);
    let broken = rewrite_package(&base, |manifest, pack| {
        let bad_c = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &unsup_chunk);
        let mut vecs: Vec<(String, usize)> = manifest["objects"].as_array().unwrap().iter().enumerate()
            .filter(|(_, r)| r["type"] == "capy.vector-object/1")
            .map(|(i, r)| (r["id"].as_str().unwrap().to_string(), i))
            .collect();
        vecs.sort();
        let (low_idx, high_idx) = (vecs[0].1, vecs[1].1);
        let objs = manifest["objects"].as_array_mut().unwrap();
        let (src_idx, dst_idx) = if objs[low_idx]["data"]["slots"].as_array().unwrap().len() == 2 {
            (low_idx, high_idx)
        } else {
            let low_slots = objs[low_idx]["data"]["slots"].clone();
            let high_slots = objs[high_idx]["data"]["slots"].clone();
            let low_items = objs[low_idx]["data"]["items"].clone();
            let high_items = objs[high_idx]["data"]["items"].clone();
            objs[low_idx]["data"]["slots"] = high_slots;
            objs[high_idx]["data"]["slots"] = low_slots;
            objs[low_idx]["data"]["items"] = high_items;
            objs[high_idx]["data"]["items"] = low_items;
            (low_idx, high_idx)
        };
        let shared_ref = objs[src_idx]["data"]["items"][0].clone();
        objs[dst_idx]["data"]["items"] = json!([shared_ref, {"ref": bad_c}]);
        objs[dst_idx]["data"]["next_item"] = json!("3");
    });
    assert!(matches!(open_outcome(broken), super::codec::OpenOutcome::Failure { .. }));
}

#[test]
fn review8_f07_async_open_prepared_resource_in_unused_slot() {
    struct AlwaysPendingSource(Arc<[u8]>);
    impl super::ByteSource for AlwaysPendingSource {
        fn byte_len(&self) -> u64 { self.0.len() as u64 }
        fn poll(&self, _offset: u64, _len: usize) -> Result<super::RangeState, String> {
            Ok(super::RangeState::Pending)
        }
        fn wait(&self, offset: u64, len: usize) -> super::store_io::FileFuture<'_, super::ByteRange> {
            let data = self.0.clone();
            Box::pin(async move {
                let start = offset as usize;
                super::ByteRange::new(data, start..start + len).map_err(str::to_string)
            })
        }
    }
    let base = save_editor(&worked_text_editor());
    let dot_bytes = unhex("10 01 08 20 06 01 01 00 00 00 00");
    let pkg = rewrite_package(&base, |manifest, pack| {
        let extra = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &dot_bytes);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": extra}));
    });
    let cancel = AtomicBool::new(false);
    let backing = super::ImmutableBacking::new(Arc::new(AlwaysPendingSource(pkg.into()))).unwrap();
    let outcome = pollster::block_on(super::codec::open_async_with_budget(
        backing, Default::default(), &cancel, crate::MemoryBudget::process(),
    )).unwrap();
    assert!(matches!(outcome, super::codec::OpenOutcome::Candidate { .. }));
}

#[test]
fn review8_f08_shared_story_and_result_parse_once_across_varying_v19() {
    let big_text = vec![b'A'; 65_536];
    let d0 = attr(1, 0, &seq(&[&blob(b"A")]));
    let c0 = attr(1, 0, &u(0));
    let big_s = cat(&[
        &attr(1, 0, &big_text),
        &attr(2, 0, &seq(&[&blob(&d0)])),
        &attr(3, 0, &seq(&[&blob(&c0)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &seq(&[&cat(&[&u(65_536), &u(0)])])),
        &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
    ]);
    let fb: Arc<[u8]> = spec_f().into();
    let rb = with_fields(&spec_r(), &[(1, 0, Some(&cat(&[&u(0), &u(65_536)])))]);
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(Resource::from(big_s)),
        Slot::TextResult(Resource::from(rb)),
        Slot::Image(test_img()),
    ]);
    let recs: Vec<Record> = (0..32usize).map(|i| {
        let mut t = TextItem::new(ItemId(i as u64 + 1), 0, 1, fb.clone());
        t.media = vec![2; i].into();
        Record::Text(Box::new(t))
    }).collect();
    let mut chunks = VectorObject::from_records(recs).chunks().to_vec();
    resolve_vector_texts(&mut chunks, &slots).unwrap();
    let mut first_s: Option<Arc<Story>> = None;
    let mut first_r: Option<Arc<TextResult>> = None;
    for chunk in &chunks {
        for rec in chunk.records() {
            let TextState::Editable { story, result: Some(res), .. } = &rec.text().unwrap().state else {
                panic!("expected editable text");
            };
            match (&first_s, &first_r) {
                (None, None) => { first_s = Some(story.clone()); first_r = Some(res.clone()); }
                (Some(fs), Some(fr)) => {
                    assert!(Arc::ptr_eq(fs, story));
                    assert!(Arc::ptr_eq(fr, res));
                }
                _ => unreachable!(),
            }
        }
    }
}

#[test]
fn review8_f09_unreachable_and_unused_text_resources_not_counted_or_inflated() {
    use flate2::{Compression, write::DeflateEncoder};
    use std::io::Write;
    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()),
    ))]);
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let plain_base = save_editor(&ed);
    let text_base = save_editor(&worked_text_editor());

    let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
    let zeros = vec![0u8; 1 << 20];
    for _ in 0..513 { enc.write_all(&zeros).unwrap(); }
    let deflated_513m = enc.finish().unwrap();
    let decoded_513m = (513u64 << 20).to_string();

    let with_unreferenced = rewrite_package(&text_base, |manifest, pack| {
        append_pack_resource(manifest, pack, "capy.text-story/1", "capy.deflate-bytes/1", json!({"decoded_bytes": decoded_513m}), &deflated_513m);
    });
    assert!(matches!(open_outcome(with_unreferenced), super::codec::OpenOutcome::Candidate { .. }));

    let with_unused_corrupt = rewrite_package(&plain_base, |manifest, pack| {
        let sid = append_pack_resource(manifest, pack, "capy.text-story/1", "capy.deflate-bytes/1", json!({"decoded_bytes": "1"}), &[0x00]);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"] = json!([{"ref": sid}]);
    });
    let super::codec::OpenOutcome::Candidate { artwork: art_c, .. } = open_outcome(with_unused_corrupt) else {
        panic!("unused corrupt deflate story slot must stay opaque and open editable");
    };
    assert_eq!(art_c.vectors.iter().count(), 1);
    assert!(matches!(art_c.vectors.iter().next().unwrap().2.slots()[0], Slot::Resource(_)));

    let with_unused_513m = rewrite_package(&plain_base, |manifest, pack| {
        let sid = append_pack_resource(manifest, pack, "capy.text-story/1", "capy.deflate-bytes/1", json!({"decoded_bytes": decoded_513m}), &deflated_513m);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"] = json!([{"ref": sid}]);
    });
    let super::codec::OpenOutcome::Candidate { artwork: art_513, .. } = open_outcome(with_unused_513m) else {
        panic!("unused 513 MiB deflate story slot must stay opaque and open editable");
    };
    assert_eq!(art_513.vectors.iter().count(), 1);
}

#[test]
fn review8_f10_and_obj1_anchor_rule3_and_opaque_v15_flags() {
    let k1_v15_flags1 = unhex("10 01 0b 20 06 01 01 00 00 00 00 e1 03 00");
    let decoded = vector_records::decode_object(&[(&k1_v15_flags1, 1)], &mut Reading::default()).unwrap();
    assert_eq!(decoded[0].records().len(), 1);
    assert_eq!(decoded[0].records()[0].path().unwrap().unknown.as_ref().unwrap().len(), 1);

    let k1_dot = unhex("10 01 08 20 06 01 01 00 00 00 00");
    let k99_v13_flags1 = unhex("b1 0c 00 04 a1 03 01 00");
    let combined = cat(&[&k1_dot, &k99_v13_flags1]);
    let decoded2 = vector_records::decode_object(&[(&combined, 2)], &mut Reading::default()).unwrap();
    assert_eq!(decoded2[0].records().len(), 2);
    assert!(matches!(decoded2[0].records()[1], Record::Opaque(_)));

    let plain_vo = VectorObject::from_records(vec![Record::Path(PathItem::new(
        ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()),
    ))]);
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e) = ed.document().create_vector_layer_edit("Plain", plain_vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let plain_base = save_editor(&ed);
    let k11_req_v31 = rec(11, &cat(&[&attr(23, 0, &q(&[1., 0., 0., 1., 0., 0.])), &attr(31, 0, &[])]), 0, 0);
    let pkg_f10 = rewrite_package(&plain_base, |manifest, pack| {
        let cid = append_pack_resource(manifest, pack, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &k11_req_v31);
        let vo = manifest["objects"].as_array_mut().unwrap().iter_mut()
            .find(|r| r["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["items"] = json!([{"ref": cid}]);
        vo["data"]["next_item"] = json!("1");
    });
    assert!(matches!(open_outcome(pkg_f10), super::codec::OpenOutcome::Preserved { .. }));
}

#[test]
fn review8_astra_90_released_groups_never_regress() {
    const GROUPS: &[(usize, char, &str, &str)] = &[
    (1, 'E', "10018001202d010501aca58903956694ba9902850f9ebcc603ca950294dc01eeb502089aa201e4379dc238a79802c27db085024001006c4030003dec0118400015a00312000000000080cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", "100170202d010501aca58903956694ba9902850f9ebcc603ca950294dc01eeb502089aa201e4379dc238a79802c27db085026c3b300038ec0118400015a00312000000000000cdcc4c3e0000403f0000803fa0020101c0020101e00208000000000000f03f8003070100050000803fa3010170"),
    (1, 'E', "1001830120300106002088db03f3e203bc97dc02c95110d25eb4a5026dd7b503f8f7028ea0029bcf01308ec701a340c0fe9b02deba024001006c4030003dec0118400015a00312010000000080000000c0000000400000003f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", "10017320300106002088db03f3e203bc97dc02c95110d25eb4a5026dd7b503f8f7028ea0029bcf01308ec701a340c0fe9b02deba026c3b300038ec0118400015a00312010000000000000000c0000000400000003fa0020101c0020101e00208000000000000f03f8003070100050000803fa3010170"),
    (1, 'E', "100160202f010400f8bdf502dcce0136b5c003cfd801f2b903dee5012ac1ba01e5f303bb3dd6c20175b1e403ca46c38301e9a6034001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000008080010100a3010170c3010100", "100155202f010400f8bdf502dcce0136b5c003cfd801f2b903dee5012ac1ba01e5f303bb3dd6c20175b1e403ca46c38301e9a6036c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f00000000a3010170"),
    (1, 'E', "100d39200a01010000f6f811e4c6014001006c28300025ec0118400015a003120000cb3fc43ecdcc4c3e0000403f0000803f80030701000500000080", "100d36200a01010000f6f811e4c6016c28300025ec0118400015a003120000cb3fc43ecdcc4c3e0000403f0000803f80030701000500000000"),
    (1, 'E', "1001a20120350104006b8dce02dfd301a0ce01ddaf03ad76c3d403b5c5d702d6db01c79803b0624491f10283c00276ceed0293e303a49b03d0f5034001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100c10339020000000000000000000000000000000000000000000024400000000000002440000000000000000000000000000000000000000000000000", "1001970120350104006b8dce02dfd301a0ce01ddaf03ad76c3d403b5c5d702d6db01c79803b0624491f10283c00276ceed0293e303a49b03d0f5036c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803fa3010170c10339020000000000000000000000000000000000000000000024400000000000002440000000000000000000000000000000000000000000000000"),
    (1, 'F', "1001a801205501270044fe3cf32516bcd603af9003b36ee8d503bfcfb601c58103a27df0bd03c77ea9ca03f7eece01c38e03b4d80382bd03cbc10280d303c8e6af038fe903a2ce73f88a01d2cd02ee5b29c89302a99d038d5bf0284001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10013b200a010001b0bad903d2e4014001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "10016e201b01820079d88903a4d3039650deed0236ada903f5ec03a29a01e5634001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10019001203d01050169b08903deac018c729c36b6aff003ae6c86bc0387d503d6e060d5e202d7b303b95977b2b703f7078ab903868d01a3df01f29c03b8e77ca7a7004001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001692038010601f5adc0029d8c039a90039cf70040848a02999b03d481c002bb2284eace028cd7020c87bf03abc40172bdad0386c801e2ea03b3ca014001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "10014120101101019eaeff01b5d5028d8603b2c3024001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001732020000300c2ac18f49501dcea018b6c3ca56fbf3dbdb3d901c29603c3c50399d7034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10019201203f05060154f8f801a1e002e398ac01965b8564dea503d48001838f02159c9801eb25843fdafc0240f4f50289db0378fa4b81c502cde87794c403f0c301fc9e034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10015d202c010401a6c1a801c8708271fbdd034dbae902e0f303a5ec01cce402c3b719bff902dc6caf9c0210a22fd4fa024001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "100185012032010400398604bdce01d57ffdf102afdcc201e0ed02bda002d2ff02d002ccce030e85d8030949afef0293557c828b02f5ee014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10018c01205b0107002b9ed002d1e601ec1aa9bc03b6f201bbe6036be17dc99301a969c5e302bdc203a8d2038ab845eefa02d9cb01d36df2b2a50185729cb202e187038aaa339bdc01f7be02d6ff0257b4f503ade602ecf903ba5287a20190e0034001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "10015d200a05010000e6d10292c5034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10016f203e010501cbc1ba02a80fe3dc02da43baca03c290039bba9703e2a381e009ee85029908b1e7036ab145f38c03fa82038fca013cddf7039ceb0378d7b403a4124001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10018301203001040058e5bd02a09c0372a09a0299b001ed9982eebc0398dcf401eaf4022394cd019db9019a2be9ce0188b703ee9f014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10018e01203b01052048d88103b7950186e5ab01d29b01ed8301f49a02ffeb6bd7ba03e22499d003834bcbf70244869f02f3ef037edd9101e88003f8e001bd83034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10015820050101012ba44001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001542001014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10014520140105012883f102b7cb02e88bec02daaf03c7bfff4001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "100166201301040063d9c603a9a803d18e01a5cd039aca014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10013120004001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "10016320100103006ab68801f7a102c2d80398cc024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "100133200201014001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001642009010100d0c1a102e0714001006c48300045ec0118400015a00312000000000000cdcc4c3e0000403f0000803f80020a80808080808080808001a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10019e01204b0106009fd4c301b07ce6c301b28102e9d803aacf01d8ff10b2a101e3fda902d4cd01b2fd02b5a203881d9c2c04a9e20187bc03bbb38902d5a301808702a39a01e27fbc920344cc73e4d0024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f800307010005000080bf80010100a3010170c3010100", ""),
    (1, 'F', "10017b20280102002baeb803b0b601aec70293a102db840290ab0313beea02806fc0d603d1ff038ad501e0d9024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003078100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001b5012062010700bbcaad02ac4de27aefbe02efc303bce602a7ecb903e6b802a4d001fd7ebdf902c7233b81d203c1af019bdf03e1ce02a5f1038dbf038ab811bae503878202e4a0020bc2a70280f201b80aab49f3a90190430ca8e202d7fe03bcccd803dbb7014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000807f80010100a3010170c3010100", ""),
    (1, 'F', "10017f202c01030177a676b3d50185ef03daa1019160c72eb594ee03b5e2039cde02b5e503b6dec902f90fa4c001a5dc014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100040000803f80010100a3010170c3010100", ""),
    (1, 'F', "100172201f0103001ea56ac1319dcf03a292025c9a25831995bdfb03f018dae103dfc4014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003072100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10015d200a01010174b98b03b3ac024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100070000803f80010100a3010170c3010100", ""),
    (1, 'P', "100188012035010500ccb59d01fd7152ccdc03969a01a6eb02f027a6b2f002ce9802d0d201ada401209d51b0dd0381cfbc03d3a501b3810389dc024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100250000803f80010100a3010170c3010100", ""),
    (1, 'F', "10017420210103015aae9b03e876cdfa02b0ab0145898f03a82c9e6ab8e8013cc1dd01fb95024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f800307017f010000803f80010100a3010170c3010100", ""),
    (1, 'F', "100199012044010501e0a5ed03e8fd012a9cf902a02980ed0281c801778e6eb6b102bbcb01900dd1b70286910136828301dab103d8b101ca778fe39b01fea001be60d14dd3ee02b8f2024001006c4230003fec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f80030901ffff03070000803f80010100a3010170c3010100", ""),
    (1, 'P', "10018c0120300103014fcc57b8f901f8ea03c3489c09c3d1013ed5f802bc30c944fdf5015fb08b01e09f01ba9302b50adbfc0282cd034001006c49300046ec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f80031001ffffffffffffffffff01050000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001742021010201f1c1f0038f6fb59203c5b7015bd19b02c38603f50fe0fe03c8d80188a8034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e0020800000000000008c08003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "100186012033010300b9851cb58b03d4ae038df6028b83b30393b401f8ae028dd903c1c102c195032fb398029ff0028ca203cf368545d79a034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f87f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001a101204e01060128d4c302ccbc02dd9d05dd8a01b0bc03e9ac0327842bb8db02950bc4840185db01baae035aafc402cc54b128ddb1024beade02e19b0282e603a65f86ae028c7d59838b019e86039f62a26f4001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020103c0020102e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10017720240102001bd626e3da03e5cf01bc63ad97028289023791d302c6c90290538615bf06f09e014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020100c0020104e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10013e200d010100008080808080808008284001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10013720060101020000004001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "100162200f0101000500008080808080808008004001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10017a204f01070172b49603ed9d03b7f702cb752c9f9601edd503f7f930d84f9f8d0188059ec8028a1448ad7eebed01db9a7cd3c302dbfa0390f0019b8602ffa203a4b38c01976121eac302c379b7ec02b6bd014001006c18200015ec011240000fa0030c000000000000cdcc4c3e000080010100a3010170c3010100", ""),
    (1, 'F', "1001352015010100d78941c2c90390b601dbda02e8ed01c79e024001006c0d20000aec0107400004a003010080010100a3010170c3010100", ""),
    (1, 'P', "10015d200a01010000eea0adfe01004001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10019201203b01050128c79d029be9031183a202e18402cbd102d40dfbcd13afe70184ee01af9a03a5d603f48a03b5a88b02e88302b170ad840238f9a402c8bd034001006c44300041ec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f80030b018080808010050000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001692015010101cf919601f4a301eca402c2c1029d63aeb2034001006c4130003eec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003080100050000803f0080010100a3010170c3010100", ""),
    (1, 'P', "100142201101020000ffffffff0700008080808010004001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "100179204801060121c3f703991bc32fabef033dbb4da017c2ee03b07f05cec501bcaf03d748968e01178fd202fcd203aebf01889801cad901b58d03429fd9029209f8a502c852e8b1de01bf644001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000807f80010100a3010170c3010100", ""),
    (1, 'F', "10015b202a010400a2d8e903cdc002c5db02a1d803ae9f490daed903dd8401b5b202de769be603dc1a78c65a82af024001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f1000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001ab012058010601938f9b029326dda60293fc03c3ba03db88029fcf1fcdbd029afa01dc1c928c03c6504ef9e803b350ca8f01b9dd031395e101b0608379fbbc01c00288fc028aaa2cd5fe02d0f902a3c503b993bf03d6e201e44c96434001006c4030003dec0118400015a00312000200000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10018201205101070181af8b01e0cb01c1e503cf0b80c0ec01cf90014ead9603eaf801c872eac8032fd3f102c76fcdce0191c70195df03bec2016cf99f018ba3022598ef03d309d94fe9ce03d99b9d03cc7f9e95039e594001006c1e20001bec0118400015a00312800000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'F', "1001a501205201060153c8df028525b49603b5a002d2ff03b1e9014e977bdea70385f701a7e8017be8d001948902dad30188fa03c24294e503eaf1da0284de0298e302c22b64f6af02d9d202b5c7c401f13fb98c02bcb6034001006c4030003dec0118400015a00312020000000080000000c000000040000000408002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001792026010401f4850ecfe00346b633dd9602e09802b0980235dd6da40ad2ff03fece03d49de703b5064001006c4030003dec0118400015a00312030200000080000000c0000000400000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001692038010301e7b5b1029802bb8d0287ef02d81c8bd10233f78a03f1a601abda02ba33dcfc02ec8301af90af02d112edad01d2de01899c01dc84024001006c1e20001bec0118400015a00312060100000080000000c0000000400000803f80010100a3010170c3010100", ""),
    (1, 'F', "100160202f01040050fbcc03c1ec0224c2c501c7a403fedef403ecf301c4de01ebae02abc8ac03bc50d37dd9ef01aef703abcc014001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000807f80010100a3010170c3010100", ""),
    (1, 'F', "1001682015010201b8df6cb99903deb0e103806c968703be9c014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f000000408002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'F', "10a2ba0130200b01010025b121ff0f9200b74001006c1e20001bec0118400015a003120000fd2abd3ccdcc4c3e0000403f0000803f", ""),
    (1, 'F', "102a31200c0101002589fe03ff0fb8f9cc4001006c1e20001bec0118400015a00312000035b0603fcdcc4c3e0000403f0000803f", ""),
    (1, 'P', "101633200e0101000283fe02ff0f2ad7d2c6574001006c1e20001bec0118400015a003120000514fff3ecdcc4c3e0000403f0000803f", ""),
    (1, 'P', "100c47200a01010000b4910b8a8d0e4001006c36300033ec0118400015a0031200004206073fcdcc4c3e0000403f0000803fa002010180031102ffffffff0f054206073f01060000803f", ""),
    (1, 'P', "100e2f200a01010000bab30afbbb084001006c1e20001bec0118400015a0031204001865443e000000400000404000000040", ""),
    (1, 'P', "100f39200a010100008a87129cdf094001006c28300025ec0118400015a00312000200000000cdcc4c3e0000403f0000803f8003070100050000803f", ""),
    (1, 'F', "100514200a010100008c9102ffde0a4001006c03200000", ""),
    (1, 'F', "100746200901010000d37de3c60d4001006c36200033ec0130400015a0031200004bf3333ecdcc4c3e0000403f0000803f400015a0031200004bf3333ecdcc4c3e0000403f0000803f", ""),
    (1, 'F', "10084c200a01010000c1e9038ef9054001006c3b300038ec0118400015a003120000745c703fcdcc4c3e0000403f0000803f80020100a0020102e0020800000000000000808003070100050000803f", ""),
    (1, 'F', "10091a200a0101000089da11a0dd024001006c09200006ec0103400000", ""),
    (1, 'P', "10014d201c010300eea5c4038925bd3ed65faea2dba36e8679c6d50180886bad3d4001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10015620250102010b8fbf03e8b302bbf3028df0ce1ab4da02e38ce203d7ea01e2dd03be77a4e702ae7f4001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10019901204601060089f932d2fb02dde58ecf0304939a029a9a03eb81cc01ab8a01da8d01d5b501eea50188c10110ed8401afd601b58a289bbb02e621c6ae013599c801b9c102ed42adf8014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "100173204201060148e784029ac5035892ba029e980183cf9e03f872b3fc03d59801d290a7ba0377e88501ee8301a1ce01a92df4e802e2e20368d2b103e1fa03dc8fb003def8024001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10017a2027010401c29cd281fa5495b303f1a401c0dbcf0293890180f135c5249999fa03e1af03c37491a6034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10018001202d0104011dfc229b9303caf602fec3010bdf8703f9b702dfa6018446f4169f9282fcf89c01802c2c8bc30286bf014001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001662035010501a4e331efee0122c39582be8401e7e202b8e202e4bb8e02ab860219914ec8d001e98e02ddde01e1aad702f737a2b002b3c8024001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10017c204b010501e1eb43e85dc2f282f3c40377ce9f02ffbe03ddc103ef9a02f4ea01c859f9bbaf03d7a503ebfe01e0d00179b3d103bbb203ca46bac1037fa9ef02a3e602d4b102d19c02c67cf086014001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "10019201203b0104010f92f801bd9503f1e703b1c002f647d2b50233ecf803dca703a5810285d303fba303e88303de918602e7b603d79201f23334979103b0b1024001006c44300041ec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002068080808008daa0020101c0020101e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10019701204401050195a83092e801cf23ffd5024792ad0187e30289629d76cfc602c3b502e9df5bb22e9ab003e58c0181819201d6a801d5b202ad8001d5a1db02a9d503c99f01d88b034001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f80030701000a0000803f80010100a3010170c3010100", ""),
    (1, 'P', "100192012038010500e298ab02bbba01a4f402a22ecad6bc0398649aba02943400a34dcb9e0375e3ff01bdc8019d1da8dc0262ecdd01a860a3cd03fb90014001006c47300044ec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020101c0020101e00208000000000000f03f80030e018080808080808008000000803f80010100a3010170c3010100", ""),
    (1, 'P', "1001970120430106015a9203ced60282d901fd67eb919501dad302cd54e321f8b403cea703c0b9b20398dc01368ac502ec8501db0ab7a702ddf96ea3bf02fb7480e101f89ff702cb0f4001006c4130003eec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020103c002020100e00208000000000000f03f8003070100050000803f80010100a3010170c3010100", ""),
    (1, 'P', "10013a2009010101b8b6ad02b9114001026c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f8001015ba3010170c3010100", ""),
    (2, 'P', "10017b204a01050047caf403d5d30397b902f66390ac03dabe03fb829403bd62bd9901ddc50184910195df02979168d1d7029afd01db5594f703fe5eccaff602bbf4035283f1038ab003f3f20297634001026c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c30101001002022000", ""),
    (1, 'P', "10013b200a010100008280801000004001006c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", ""),
    (1, 'P', "100163201001010106f7ed01abb901ece40280ea024001006c4030003dec0118400015a00312000000000000cdcc4c3e0000403f0000803f8002028002a0020103c0020101e00208000000000000f03f800307010005000040bf80010100a3010170c3010100", ""),
    (1, 'E', "10015f202e01040012f59002e0d10291fc03eea00265dfc401db9f03cae301cef803c5e18e01b9ed02f3ab03f57194ea1be5194001006c1e20171bec0118400015a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", "100154202e01040012f59002e0d10291fc03eea00265dfc401db9f03cae301cef803c5e18e01b9ed02f3ab03f57194ea1be5196c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803fa3010170"),
    (1, 'E', "10016a2039010401dabf1a8d8901c1cc02f82d0684a503a5fe03adc902f5c902839d3bd1f801b4f903cdd402dff202ffab02299d84019807afee03989f024001006c1e20001bec0118401d15a00312000000000000cdcc4c3e0000403f0000803f80010100a3010170c3010100", "10015f2039010401dabf1a8d8901c1cc02f82d0684a503a5fe03adc902f5c902839d3bd1f801b4f903cdd402dff202ffab02299d84019807afee03989f026c1e20001bec0118400015a00312000000000000cdcc4c3e0000403f0000803fa3010170"),
    (1, 'P', "10012c200701015c000000004001006c1e20001bec0118400015a0031200007973403fcdcc4c3e0000403f0000803f", ""),
    (1, 'P', "10d64d33200e01010002c6db02ff0fb2b289d2434001006c1e20001bec0118400015a00312000056d2523ecdcc4c3e0000403f0000803f", ""),
    ];
    let rank = |c: char| match c { 'F' => 0u8, 'P' => 1, 'E' => 2, _ => unreachable!() };
    for (idx, &(recs, released, hex, fresh_hex)) in GROUPS.iter().enumerate() {
        let raw = unhex(hex);
        let mut reading = Reading::default();
        let res = vector_records::decode_object(&[(&raw, recs)], &mut reading);
        let actual = match &res {
            Ok(_) => 'E',
            Err(DecodeError::Unsupported(_)) => 'P',
            Err(DecodeError::Invalid(_)) => 'F',
            Err(other) => panic!("group {}: unexpected error {other:?}", idx + 1),
        };
        assert!(
            rank(actual) >= rank(released),
            "group {} regressed: released={released} actual={actual} ({res:?})",
            idx + 1,
        );
        if !fresh_hex.is_empty() {
            let chunks = res.unwrap();
            assert_eq!(vector_records::encode_chunk(&chunks[0]), unhex(fresh_hex), "group {} fresh bytes", idx + 1);
        }
    }
}

fn r9_deflate(raw: Vec<u8>) -> Resource<[u8]> {
    use crate::authored::{EncodedBytes, ResourceEncoding};
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(&raw).unwrap();
    Resource::with_id_and_encoded(PortableId::random(), raw.into(), EncodedBytes { encoding: ResourceEncoding::Deflate, bytes: enc.finish().unwrap().into() })
}
fn r9_editor(vo: VectorObject) -> crate::Editor {
    let mut e = crate::Editor::new(crate::Document::new(PortableId::random(), 256, 256, crate::DocumentNames { paint: "p".into(), paper: "bg".into() }));
    let (_, edit) = e.document().create_vector_layer_edit("V", vo, None, 0).unwrap();
    e.perform(edit).unwrap();
    e
}
fn r9_first_vo(e: &crate::Editor) -> VectorObject { e.document().artwork.vectors.iter().next().unwrap().2.clone() }
fn r9_apply(e: &mut crate::Editor, next: VectorObject) -> Result<(), crate::DocumentError> {
    let (vh, _, _) = e.document().artwork.vectors.iter().next().unwrap();
    let layer = e.document().scene().vector_owner(vh).unwrap();
    let edit = e.document().vector_object_edit(layer, next)?;
    e.perform(edit)
}
fn r9_settled_obj(linked: bool, balloon: bool) -> VectorObject {
    let ff = if linked {
        cat(&[&attr(1, 0, &[3]), &attr(10, 0, &cat(&[&[1, 1, 1, 0, u8::from(balloon), 1], &q(&[0.])]))])
    } else {
        spec_f()
    };
    let mut t = TextItem::new(ItemId(1), 0, 1, ff.into());
    t.media = Box::new([2]);
    if linked { t.links = Box::new([ItemId(2)]); }
    let mut p = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    if balloon {
        p.balloon = Some(Arc::new(BalloonRecipe {
            next_key: 3,
            bodies: Box::new([1, 2].map(|key| BalloonBody { key, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse })),
            tails: Box::default(),
        }));
    }
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(r9_deflate(cat(&[&spec_s(), &unhex("e0 07 00")]))),
        Slot::TextResult(r9_deflate(spec_r())),
        Slot::Image(test_img()),
    ]);
    let mut cs = VectorObject::from_records(vec![Record::Text(Box::new(t)), Record::Path(p)]).chunks().to_vec();
    resolve_vector_texts(&mut cs, &slots).unwrap();
    VectorObject::with_slots(cs, slots).with_captured_fallback(test_img(), Affine64::default()).unwrap()
}

#[test]
fn review9_f1_restyle_protects_opaque_kind5_balloon_recipe() {
    let before = r9_settled_obj(true, true);
    let pos = before.find(ItemId(2)).unwrap();
    let mut path = before.record(pos).unwrap().path().unwrap().clone();
    let mut raw = encode_balloon(&path.balloon.take().unwrap(), vector_records::fingerprint(&path));
    assert_eq!(&raw[..5], &[5, 3, 2, 1, 0]);
    raw[4] = 6;
    path.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty { tag: vector_records::LIVE_SHAPE, value: raw.clone().into() }]));
    let next = before.with_paths([(pos, path)]).unwrap();
    let bytes = save_editor(&r9_editor(next));
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(bytes) else { panic!("expected editable drawing") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let v = r9_first_vo(&e);
    let pos = v.find(ItemId(2)).unwrap();
    let p = v.record(pos).unwrap().path().unwrap();
    assert!(p.balloon.is_none());
    assert_eq!(p.unknown.as_ref().unwrap()[0].value.as_ref(), raw.as_slice());
    let ink = PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None });
    let restyled = v.with_paths([(pos, p.with_style(Arc::new(Style::new(vec![ink]))))]).unwrap();
    assert!(r9_apply(&mut e, restyled).is_err(), "restyling must not delete an opaque kind-5 balloon recipe linked by settled text");
    let super::codec::OpenOutcome::Candidate { artwork: after, .. } = open_outcome(save_editor(&e)) else { panic!("expected candidate") };
    let p_after = after.vectors.iter().next().unwrap().2.record(pos).unwrap().path().unwrap();
    assert_eq!(p_after.unknown.as_ref().unwrap()[0].value.as_ref(), raw.as_slice());
}

#[test]
fn review9_f2_one_id_named_and_opaque_reconciles_in_all_orders() {
    let raw = save_editor(&worked_text_editor());
    for mode in 0..4 {
        let pkg = rewrite_package(&raw, |m, _| {
            let v = &mut m["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"];
            let old = v["slots"].clone();
            if mode < 2 {
                v["slots"].as_array_mut().unwrap().push(old[mode].clone());
            } else if mode == 2 {
                v["slots"].as_array_mut().unwrap().push(old[0].clone());
                v["slots"].as_array_mut().unwrap().push(old[1].clone());
            } else {
                let chunk_ref = v["items"][1].clone();
                v["slots"].as_array_mut().unwrap().push(chunk_ref);
            }
        });
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("dup slot mode {mode} must open editable") };
        assert_eq!(artwork.vectors.iter().count(), 1);
        let editor = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
        let resaved = save_editor(&editor);
        assert!(matches!(open_outcome(resaved), super::codec::OpenOutcome::Candidate { .. }), "dup slot mode {mode} resave must reopen editable");
        if mode == 3 {
            let cancel = AtomicBool::new(false);
            let cap = editor.capture(1, Default::default()).unwrap();
            let transfer = pollster::block_on(super::transfer::PreparedTransfer::capture_async(
                &cap, &None, &cancel, &crate::MemoryBudget::process(),
            )).unwrap();
            let desc = serde_json::from_slice(&serde_json::to_vec(transfer.descriptor()).unwrap()).unwrap();
            let chunks = (0..transfer.payload_count()).map(|i| vec![Arc::from(transfer.read_chunk(i, 0, transfer.payload_len(i).unwrap() as usize).unwrap())]).collect();
            let adopted = pollster::block_on(super::transfer::PreparedTransfer::from_chunks(desc, chunks)).unwrap().adopt_verified(Default::default(), &cancel).unwrap();
            assert_eq!(adopted.artwork.vectors.iter().count(), 1);
        }
    }

    for rev in [false, true] {
        let pkg = rewrite_package(&raw, |m, p| {
            let src = m["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap().clone();
            let op_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &rec(99, b"", 2, 0));
            let mut locked = src;
            locked["id"] = json!(if rev { "00000000000022222222222222222222" } else { "ffffffffffff22222222222222222222" });
            locked["data"]["items"].as_array_mut().unwrap().push(json!({"ref": op_id}));
            locked["data"]["next_item"] = json!("3");
            m["objects"].as_array_mut().unwrap().push(locked);
        });
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("crosstrue rev={rev} must open 1 editable + 1 locked") };
        assert_eq!((artwork.vectors.iter().count(), artwork.objects.iter().count()), (1, 1));
        let resaved = save_editor(&crate::Editor::new(crate::Document::from_artwork(artwork).unwrap()));
        let super::codec::OpenOutcome::Candidate { artwork: again, .. } = open_outcome(resaved) else { panic!("crosstrue rev={rev} resave must reopen") };
        assert_eq!((again.vectors.iter().count(), again.objects.iter().count()), (1, 1));
    }

    let orig = r9_settled_obj(false, false);
    for delete_first in [false, true] {
        let mut e = r9_editor(orig.clone());
        let (_, add) = e.document().create_vector_layer_edit("copy", orig.clone(), None, 1).unwrap();
        e.perform(add).unwrap();
        let handles: Vec<_> = e.document().artwork.vectors.iter().map(|(h, _, _)| h).collect();
        let target_h = if delete_first { handles[0] } else { handles[1] };
        let layer = e.document().scene().vector_owner(target_h).unwrap();
        let cur = e.document().artwork.vectors.get(target_h).unwrap().clone();
        let next = cur.replace([(cur.find(ItemId(1)).unwrap(), None)]).insert_back(vec![Record::Group(GroupItem::new(ItemId(4))), Record::End]);
        let edit = e.document().vector_object_edit(layer, next).unwrap();
        e.perform(edit).unwrap();
        let bytes = save_editor(&e);
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(bytes) else {
            panic!("shared named+opaque S/R across layers (delete_first={delete_first}) must open editable");
        };
        assert_eq!(artwork.vectors.iter().count(), 2);
        let resaved = save_editor(&crate::Editor::new(crate::Document::from_artwork(artwork).unwrap()));
        assert!(matches!(open_outcome(resaved), super::codec::OpenOutcome::Candidate { .. }));
    }

    for rev in [false, true] {
        for cached in [false, true] {
            let pkg = rewrite_package(&raw, |m, p| {
                let id = m["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap()["id"].clone();
                let uid = if rev { "00000000000011111111111111111111" } else { "ffffffffffff11111111111111111111" };
                let k5 = rec(5, &cat(&[&attr(15, 8, &[0]), &attr(16, 8, &[1]), &attr(18, 0, &spec_f())]), 1, 0);
                let a = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &k5);
                let b = if cached { a } else { append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &k5) };
                let c = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 2}), &cat(&[&rec(8, &attr(26, 0, &q(&[2.])), 2, 4), &[0]]));
                let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["id"] == id).unwrap();
                vo["data"]["items"][1] = json!({"ref": a});
                vo["data"]["next_item"] = json!("3");
                let mut other = vo.clone();
                other["id"] = json!(uid);
                other["data"]["slots"].as_array_mut().unwrap().pop();
                other["data"]["items"][1] = json!({"ref": b});
                other["data"]["items"].as_array_mut().unwrap().push(json!({"ref": c}));
                m["objects"].as_array_mut().unwrap().push(other);
            });
            let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else {
                panic!("short-owner rev={rev} cached={cached} must open 1 editable + 1 locked");
            };
            assert_eq!((artwork.vectors.iter().count(), artwork.objects.iter().count()), (1, 1), "short-owner rev={rev} cached={cached}");
            let resaved = save_editor(&crate::Editor::new(crate::Document::from_artwork(artwork).unwrap()));
            let super::codec::OpenOutcome::Candidate { artwork: again, .. } = open_outcome(resaved) else {
                panic!("short-owner rev={rev} cached={cached} resave must reopen");
            };
            assert_eq!((again.vectors.iter().count(), again.objects.iter().count()), (1, 1));
        }
    }
}

#[test]
fn review9_f3_drawing_512mib_named_text_budget_enforced_in_editor_and_writer() {
    let base_s = spec_s();
    let each_r_len = ((512usize << 20) - base_s.len()) / 8;
    let pad_len = each_r_len - spec_r().len() - 6;
    let mut big_r = spec_r();
    big_r.extend(attr(31, 1, &vec![0u8; pad_len]));
    let diff = each_r_len - big_r.len();
    let mut big_r_last = spec_r();
    big_r_last.extend(attr(31, 1, &vec![0u8; pad_len + diff + ((512usize << 20) - base_s.len() - each_r_len * 8)]));
    let r_z = r9_deflate(big_r.clone());
    let mut slots: Vec<Slot> = vec![Slot::TextStory(r9_deflate(base_s.clone()))];
    let mut records = Vec::new();
    for i in 0..8usize {
        let res = if i < 7 { r_z.alias(PortableId::random()) } else { r9_deflate(big_r_last.clone()) };
        slots.push(Slot::TextResult(res));
        records.push(Record::Text(Box::new(TextItem::new(ItemId(i as u64 + 1), 0, i + 1, spec_f().into()))));
    }
    let total_named: usize = slots.iter().map(|s| match s { Slot::TextStory(b) | Slot::TextResult(b) => b.len(), _ => 0 }).sum();
    assert_eq!(total_named, 512 << 20);
    let vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), slots.into())
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let bytes = save_editor(&r9_editor(vo.clone()));
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(bytes) else { panic!("exact 512 MiB must open") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let extra_vo = r9_first_vo(&worked_text_editor());
    let over_res = e.document().create_vector_layer_edit("Over", extra_vo.clone(), None, 1).and_then(|(_, edit)| e.perform(edit));
    assert!(over_res.is_err(), "editor must refuse adding named text resources past 512 MiB");
    let mut manual_art = e.document().artwork.clone();
    let vh = manual_art.vectors.insert(PortableId::random(), extra_vo).unwrap();
    let occ = manual_art.occurrences.insert(PortableId::random(), crate::authored::Occurrence::new(crate::authored::OccurrenceContent::Vector(vh), "Over")).unwrap();
    let root_stack = manual_art.compositions.get(manual_art.root).unwrap().result;
    manual_art.stacks.get_mut(root_stack).unwrap().entries.push(occ);
    assert!(super::artwork_records::encode(&manual_art, &AtomicBool::new(false)).is_err(), "writer must also refuse named text resources past 512 MiB");
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
    let reused_vo = r9_first_vo(&e);
    let (_, add_reused) = e.document().create_vector_layer_edit("Shared", reused_vo, None, 1).unwrap();
    e.perform(add_reused).unwrap();
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
}

#[test]
fn review9_f4_deleting_last_text_keeps_anchor_and_saves_cleanly() {
    let orig = r9_settled_obj(false, false);
    let mut e = r9_editor(orig.clone());
    let v = r9_first_vo(&e);
    let next = v.replace([(v.find(ItemId(1)).unwrap(), None)]);
    assert_eq!(next.needs_fallback(), next.anchor_resource().is_some(), "rechunked must agree with needs_fallback");
    r9_apply(&mut e, next).unwrap();
    let bytes = save_editor(&e);
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(bytes) else { panic!("must reopen editable") };
    assert_eq!(artwork.vectors.iter().count(), 1);
    assert!(e.undo().unwrap());
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
}

#[test]
fn review9_f5_nesting_depth_counts_empty_v3_and_rechecks_on_vocab_change() {
    let geo = unhex("01 01 00 00 00 00");
    let raw_base = save_editor(&worked_text_editor());

    let empty_v3_pkg = rewrite_package(&raw_base, |m, p| {
        let g = rec(1, &cat(&[&attr(1, 0, &geo), &attr(3, 12, &[])]), 1, 0);
        let id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &g);
        let vo = &mut m["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"];
        vo["items"] = json!([{"ref": id}]);
        vo["next_item"] = json!("2");
        vo.as_object_mut().unwrap().remove("fallback");
        vo["slots"] = json!([]);
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(empty_v3_pkg) else { panic!() };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let v = r9_first_vo(&e);
    let wrapped64 = v.insert_front((2..66).map(|i| Record::Group(GroupItem::new(ItemId(i)))).collect()).insert_back(vec![Record::End; 64]);
    assert!(r9_apply(&mut e, wrapped64).is_err(), "64 K8 parents over explicit empty V3 reaches depth 65 and must be refused");
    let wrapped63 = v.insert_front((2..65).map(|i| Record::Group(GroupItem::new(ItemId(i)))).collect()).insert_back(vec![Record::End; 63]);
    r9_apply(&mut e, wrapped63).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(save_editor(&e)) else { panic!("depth 64 must reopen editable") };
    assert_eq!(reopened.vectors.iter().count(), 1);

    let deep_v3 = cat(&[&unhex("c5 0c 00 00").repeat(64), &[0u8; 64]]);
    let deep_v3_pkg = rewrite_package(&raw_base, |m, p| {
        let g = rec(1, &cat(&[&attr(1, 0, &geo), &attr(3, 12, &deep_v3)]), 1, 0);
        let id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &g);
        let vo = &mut m["objects"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.vector-object/1").unwrap()["data"];
        vo["items"] = json!([{"ref": id}]);
        vo["next_item"] = json!("2");
        vo.as_object_mut().unwrap().remove("fallback");
        vo["slots"] = json!([]);
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(deep_v3_pkg) else { panic!("released deep V3 must open") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let v = r9_first_vo(&e);
    let mut p = v.paths().next().unwrap().1.clone();
    p.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero)));
    let next = v.with_paths([(v.find(ItemId(1)).unwrap(), p)]).unwrap();
    assert!(r9_apply(&mut e, next).is_err(), "adding V25 clip switches to new vocabulary where depth 65 must be refused");
}

#[test]
fn review9_f6_undo_and_redo_work_after_adding_linked_balloon_body() {
    let mut e = r9_editor(r9_settled_obj(true, true));
    let v = r9_first_vo(&e);
    let pos = v.find(ItemId(2)).unwrap();
    let mut p = v.record(pos).unwrap().path().unwrap().clone();
    let b = Arc::make_mut(p.balloon.as_mut().unwrap());
    let mut bodies = b.bodies.to_vec();
    let mut extra = bodies[0].clone();
    extra.key = 3;
    bodies.push(extra);
    b.bodies = bodies.into_boxed_slice();
    b.next_key = 4;
    r9_apply(&mut e, v.with_paths([(pos, p)]).unwrap()).unwrap();
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
    assert!(e.undo().unwrap(), "undo must restore exact earlier balloon state");
    assert_eq!(r9_first_vo(&e).record(pos).unwrap().path().unwrap().balloon.as_ref().unwrap().bodies.len(), 2);
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
    assert!(e.redo().unwrap(), "redo must reapply added balloon body");
    assert_eq!(r9_first_vo(&e).record(pos).unwrap().path().unwrap().balloon.as_ref().unwrap().bodies.len(), 3);
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
}

#[test]
fn review9_f7_frozen_slots_reject_id_or_encoding_change_with_equal_bytes() {
    let mut e = r9_editor(r9_settled_obj(false, false));
    let v = r9_first_vo(&e);
    let Slot::TextStory(orig_s) = &v.slots()[0] else { panic!() };
    let Slot::TextResult(orig_r) = &v.slots()[1] else { panic!() };
    for (idx, replacement) in [
        (0, Slot::TextStory(r9_deflate(orig_s.to_vec()))),
        (0, Slot::TextStory(Resource::with_id(orig_s.id(), Arc::from(orig_s.as_ref())))),
        (1, Slot::TextResult(r9_deflate(orig_r.to_vec()))),
        (1, Slot::TextResult(Resource::with_id(orig_r.id(), Arc::from(orig_r.as_ref())))),
    ] {
        let mut slots = v.slots().to_vec();
        slots[idx] = replacement;
        let next = VectorObject::with_slots(v.chunks().to_vec(), slots.into());
        assert!(r9_apply(&mut e, next).is_err(), "changing slot {idx} ID or stored encoding must be refused");
    }
}

#[test]
fn review9_f8_shared_s_and_r_parsed_once_per_reader_across_objects() {
    let mut t = TextItem::new(ItemId(1), 0, 1, spec_f().into());
    t.media = Box::new([2]);
    let big = with_fields(&spec_s(), &[(1, 0, Some(&vec![65; 65536])), (5, 0, Some(&cat(&[&[1], &u(65536), &[0]])))]);
    let sl: Arc<[Slot]> = Arc::from([Slot::TextStory(r9_deflate(big)), Slot::TextResult(r9_deflate(spec_r())), Slot::Image(test_img())]);
    let mut cs = VectorObject::from_records(vec![Record::Text(Box::new(t))]).chunks().to_vec();
    resolve_vector_texts(&mut cs, &sl).unwrap();
    let v = VectorObject::with_slots(cs, sl).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let raw = save_editor(&r9_editor(v));
    let pkg = rewrite_package(&raw, |m, _| {
        let src = m["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap().clone();
        for _ in 1..32 {
            let mut o = src.clone();
            o["id"] = json!(PortableId::random());
            m["objects"].as_array_mut().unwrap().push(o);
        }
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("expected candidate") };
    assert_eq!(artwork.vectors.iter().count(), 32);
    let mut stories = BTreeSet::new();
    let mut results = BTreeSet::new();
    for (_, _, vo) in artwork.vectors.iter() {
        let t = vo.records().find_map(|(_, r)| r.text()).unwrap();
        let TextState::Editable { story, result: Some(res), .. } = &t.state else { panic!("expected editable text") };
        stories.insert(Arc::as_ptr(story));
        results.insert(Arc::as_ptr(res));
    }
    assert_eq!((stories.len(), results.len()), (1, 1), "32 objects sharing S and R must parse each once per reader");

    let f_area = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &cat(&[&[1, 1, 1, 0, 0, 1], &q(&[0.])]))]);
    let r_img = with_fields(&spec_r(), &[(8, 0, Some(&seq(&[&draw_op(1, &cat(&[&[0], &q(&[1., 0., 0., 1., 0., 0.]), &[1, 0, 0]]))])))]);
    let shared_slots: Arc<[Slot]> = Arc::from([Slot::TextStory(r9_deflate(spec_s())), Slot::TextResult(r9_deflate(r_img)), Slot::Image(test_img())]);
    let mut t_good = TextItem::new(ItemId(1), 0, 1, f_area.clone().into());
    t_good.media = Box::new([2]);
    t_good.links = Box::new([ItemId(2)]);
    let mut cs_good = VectorObject::from_records(vec![
        Record::Text(Box::new(t_good)),
        Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()))),
    ]).chunks().to_vec();
    resolve_vector_texts(&mut cs_good, &shared_slots).unwrap();
    let vo_good = VectorObject::with_slots(cs_good, shared_slots).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let shared_raw = save_editor(&r9_editor(vo_good));
    let two_objs = rewrite_package(&shared_raw, |m, p| {
        let src = m["objects"].as_array().unwrap().iter().find(|r| r["type"] == "capy.vector-object/1").unwrap().clone();
        let bad_link = rec(5, &cat(&[&attr(15, 8, &[0]), &attr(16, 8, &[1]), &attr(18, 0, &f_area), &attr(19, 8, &[2])]), 1, 0);
        let bad_link_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &bad_link);
        let bad_media = rec(5, &cat(&[&attr(15, 8, &[0]), &attr(16, 8, &[1]), &attr(18, 0, &f_area), &attr(22, 4, &[2])]), 1, 0);
        let bad_media_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &bad_media);
        let path_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &rec(1, &attr(1, 0, &vector_records::encode_geometry(&rect_geo(0., 0., 10., 10.))), 2, 0));
        let mut o_settled = src.clone();
        o_settled["id"] = json!(PortableId::random());
        o_settled["data"]["items"][1] = json!({"ref": bad_link_id});
        let mut o_locked = src;
        o_locked["id"] = json!(PortableId::random());
        o_locked["data"]["items"] = json!([o_locked["data"]["items"][0].clone(), {"ref": bad_media_id}, {"ref": path_id}]);
        m["objects"].as_array_mut().unwrap().push(o_settled);
        m["objects"].as_array_mut().unwrap().push(o_locked);
    });
    let super::codec::OpenOutcome::Candidate { artwork: checked, .. } = open_outcome(two_objs) else { panic!("shared S/R with per-object F-link & R8-media checks") };
    assert_eq!((checked.vectors.iter().count(), checked.objects.iter().count()), (2, 1));
    let mut editable_texts = 0;
    let mut settled_texts = 0;
    for (_, _, vo) in checked.vectors.iter() {
        let t = vo.records().find_map(|(_, r)| r.text()).unwrap();
        if t.state.is_settled() { settled_texts += 1; } else { editable_texts += 1; }
    }
    assert_eq!((editable_texts, settled_texts), (1, 1));
}

#[test]
fn review9_invariant_random_edits_save_reopen_and_undo() {
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn pick(&mut self, n: usize) -> usize { (self.next() as usize) % n }
    }

    let steps: usize = std::env::var("CAPY_TEXT_INVARIANT_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(200);
    let img = test_img();
    let story_ok = r9_deflate(spec_s());
    let story_settled = r9_deflate(cat(&[&spec_s(), &unhex("e0 07 00")]));
    let result_ok = r9_deflate(spec_r());
    let f_linked_balloon = super::text_frame::encode_frame(&Frame::area(vec![Region {
        operands: Box::new([Operand::Linked { link: 0, part_key: 1 }]),
        padding: Padding::Disk(0.),
    }]));
    let make_balloon = || BalloonRecipe {
        next_key: 3,
        bodies: Box::new([1, 2].map(|key| BalloonBody { key, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse })),
        tails: Box::default(),
    };
    let mut p_balloon = PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    p_balloon.balloon = Some(Arc::new(make_balloon()));
    let mut p_future = PathItem::new(ItemId(4), Arc::new(rect_geo(20., 0., 10., 10.)), Arc::new(Style::default()));
    let mut future_raw = encode_balloon(&make_balloon(), vector_records::fingerprint(&p_future));
    future_raw[4] = 6;
    p_future.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty { tag: vector_records::LIVE_SHAPE, value: future_raw.clone().into() }]));
    let mut t_edit = TextItem::new(ItemId(1), 0, 2, spec_f().into());
    t_edit.media = Box::new([3]);
    let mut t_settled_a = TextItem::new(ItemId(3), 1, 2, f_linked_balloon.clone().into());
    t_settled_a.media = Box::new([3]);
    t_settled_a.links = Box::new([ItemId(2)]);
    let mut t_settled_b = TextItem::new(ItemId(5), 1, 2, f_linked_balloon.clone().into());
    t_settled_b.media = Box::new([3]);
    t_settled_b.links = Box::new([ItemId(4)]);
    let p_plain = PathItem::new(ItemId(6), Arc::new(rect_geo(40., 0., 10., 10.)), Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])));
    let p_ref_target = PathItem::new(ItemId(7), Arc::new(rect_geo(60., 0., 10., 10.)), Arc::new(Style::default()));
    let opaque_ign = crate::authored::vector::OpaqueRecord { kind: (99 << 4) | 1, id: 8, properties: attr(99, 5, &[7]).into() };
    let slots: Arc<[Slot]> = Arc::from([
        Slot::TextStory(story_ok.clone()),
        Slot::TextStory(story_settled.clone()),
        Slot::TextResult(result_ok.clone()),
        Slot::Image(img.clone()),
    ]);
    let mut p_edit_balloon = PathItem::new(ItemId(11), Arc::new(rect_geo(80., 0., 20., 16.)), Arc::new(Style::default()));
    p_edit_balloon.balloon = Some(Arc::new(make_balloon()));
    let mut t_edit_linked = TextItem::new(ItemId(12), 0, 2, f_linked_balloon.clone().into());
    t_edit_linked.media = Box::new([3]);
    t_edit_linked.links = Box::new([ItemId(11)]);
    let seed_records = vec![
        Record::Text(Box::new(t_edit)),
        Record::Path(p_balloon),
        Record::Text(Box::new(t_settled_a)),
        Record::Path(p_future),
        Record::Text(Box::new(t_settled_b)),
        Record::Group(GroupItem::new(ItemId(9))),
        Record::Path(p_plain),
        Record::End,
        Record::Path(p_ref_target),
        Record::Opaque(opaque_ign),
        Record::Path(p_edit_balloon),
        Record::Text(Box::new(t_edit_linked)),
    ];
    let mut cs = VectorObject::from_records(seed_records).chunks().to_vec();
    resolve_vector_texts(&mut cs, &slots).unwrap();
    let vo_main = VectorObject::with_slots(cs, slots.clone()).with_captured_fallback(img.clone(), Affine64::default()).unwrap();
    assert!(!vo_main.record(vo_main.find(ItemId(12)).unwrap()).unwrap().text().unwrap().state().is_settled(), "t_edit_linked must start editable");
    let mut vo_sibling_cs = VectorObject::from_records(vec![
        Record::Text(Box::new(TextItem::new(ItemId(1), 0, 2, spec_f().into()))),
        Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(5., 5., 8., 8.)), Arc::new(Style::default()))),
    ]).chunks().to_vec();
    resolve_vector_texts(&mut vo_sibling_cs, &slots).unwrap();
    let vo_sibling = VectorObject::with_slots(vo_sibling_cs, slots).with_captured_fallback(img.clone(), Affine64::default()).unwrap();
    let vo_plain_a = VectorObject::from_records(vec![
        Record::Path(PathItem::new(ItemId(1), Arc::new(rect_geo(0., 20., 10., 10.)), Arc::new(Style::default()))),
        Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(12., 20., 10., 10.)), Arc::new(Style::default()))),
    ]).with_next_item(5);
    let vo_plain_b = VectorObject::from_records(vec![
        Record::Path(PathItem::new(ItemId(3), Arc::new(rect_geo(24., 20., 10., 10.)), Arc::new(Style::default()))),
    ]);

    let mut e = r9_editor(vo_main);
    let (_, add_sib) = e.document().create_vector_layer_edit("Sibling", vo_sibling, None, 1).unwrap();
    e.perform(add_sib).unwrap();
    let (_, add_pa) = e.document().create_vector_layer_edit("PlainLower", vo_plain_a, None, 0).unwrap();
    e.perform(add_pa).unwrap();
    let (_, add_pb) = e.document().create_vector_layer_edit("PlainUpper", vo_plain_b, None, 0).unwrap();
    e.perform(add_pb).unwrap();
    let base_bytes = save_editor(&e);
    let seeded_pkg = rewrite_package(&base_bytes, |m, p| {
        let objs = m["objects"].as_array_mut().unwrap();
        let first_idx = objs.iter().position(|r| r["type"] == "capy.vector-object/1" && r["data"].get("slots").is_some()).unwrap();
        let first_s = objs[first_idx]["data"]["slots"][0].clone();
        objs[first_idx]["data"]["slots"].as_array_mut().unwrap().push(first_s.clone());
        let empty_v3 = rec(1, &cat(&[&attr(1, 0, &unhex("01 01 00 00 00 00")), &attr(3, 12, &[])]), 15, 0);
        let empty_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &empty_v3);
        let objs = m["objects"].as_array_mut().unwrap();
        objs[first_idx]["data"]["items"].as_array_mut().unwrap().push(json!({"ref": empty_id}));
        objs[first_idx]["data"]["next_item"] = json!("16");

        let deep_v3 = cat(&[&unhex("c5 0c 00 00").repeat(64), &[0u8; 64]]);
        let deep_rec = rec(1, &cat(&[&attr(1, 0, &unhex("01 01 00 00 00 00")), &attr(3, 12, &deep_v3)]), 1, 0);
        let deep_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &deep_rec);
        let deep_obj_id = PortableId::random();
        let deep_occ_id = PortableId::random();
        m["objects"].as_array_mut().unwrap().push(json!({
            "id": deep_obj_id, "type": "capy.vector-object/1",
            "data": {"items": [{"ref": deep_id}], "next_item": "2"}
        }));
        m["objects"].as_array_mut().unwrap().push(json!({
            "id": deep_occ_id, "type": "capy.occurrence/3",
            "data": {"content": {"object": {"ref": deep_obj_id}}, "name": "DeepReleased"}
        }));

        let locked_chunk = rec(95, b"", 2, 0);
        let locked_id = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &locked_chunk);
        let locked_big_s = cat(&[&spec_s(), &attr(31, 0, &vec![7u8; 2048])]);
        let locked_big_s_id = append_pack_resource(m, p, "capy.text-story/1", "capy.text-story/1", json!({}), &locked_big_s);
        let objs = m["objects"].as_array_mut().unwrap();
        let fb = objs[first_idx]["data"]["fallback"].clone();
        let anchor_ref = objs[first_idx]["data"]["items"][0].clone();
        let locked_obj_id = PortableId::random();
        let locked_occ_id = PortableId::random();
        objs.push(json!({
            "id": locked_obj_id, "type": "capy.vector-object/1",
            "data": {"items": [anchor_ref, {"ref": locked_id}], "next_item": "3", "slots": [first_s, {"ref": locked_big_s_id}], "fallback": fb}
        }));
        objs.push(json!({
            "id": locked_occ_id, "type": "capy.occurrence/3",
            "data": {"content": {"object": {"ref": locked_obj_id}}, "name": "LockedShared"}
        }));
        let root_stack = objs.iter_mut().find(|r| r["type"] == "capy.stack/1").unwrap();
        root_stack["data"]["entries"].as_array_mut().unwrap().insert(0, json!({"ref": deep_occ_id}));
        root_stack["data"]["entries"].as_array_mut().unwrap().insert(0, json!({"ref": locked_occ_id}));
    });

    let verify_save_reopen = |editor: &crate::Editor, step: usize, op: &str, budget_checks: &mut usize| {
        let cancel = AtomicBool::new(false);
        let cap = editor.capture(1, Default::default()).unwrap_or_else(|err| panic!("step {step} ({op}) capture failed: {err:?}"));
        let mut bytes = Vec::new();
        super::codec::PreparedPackage::prepare(&cap, None, &cancel)
            .unwrap_or_else(|err| panic!("step {step} ({op}) prepare failed: {err}"))
            .write(&mut bytes, &cancel)
            .unwrap_or_else(|err| panic!("step {step} ({op}) write failed: {err}"));
        let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(bytes.clone()) else {
            panic!("step {step} ({op}) saved drawing did not reopen as editable Candidate");
        };
        let cur = &editor.document().artwork;
        assert_eq!(reopened.vectors.iter().count(), cur.vectors.iter().count(), "step {step} ({op}) editable vector count");
        assert_eq!(reopened.objects.iter().count(), cur.objects.iter().count(), "step {step} ({op}) locked object count");
        let cur_by_id: BTreeMap<_, _> = cur.vectors.iter().map(|(_, id, v)| (id, v)).collect();
        for (_, id, rv) in reopened.vectors.iter() {
            let cv = cur_by_id[&id];
            assert_eq!(cv.needs_fallback(), cv.anchor_resource().is_some(), "step {step} ({op}) anchor predicate");
            assert_eq!(rv.record_count(), cv.record_count(), "step {step} ({op}) record count");
            assert_eq!(rv.slots().len(), cv.slots().len(), "step {step} ({op}) slot count");
            for chunk in cv.chunks() {
                let expected_len = chunk.encoded_len().unwrap_or_else(|| vector_records::encode_chunk(chunk).len());
                assert_eq!(chunk.wire_len(), expected_len, "step {step} ({op}) wire_len mismatch");
                assert!(chunk.wire_bound() >= expected_len, "step {step} ({op}) wire_bound {} < encoded {}", chunk.wire_bound(), expected_len);
            }
            for (c_rec, r_rec) in cv.records().map(|(_, r)| r).zip(rv.records().map(|(_, r)| r)) {
                match (c_rec, r_rec) {
                    (Record::Text(ct), Record::Text(rt)) => {
                        assert_eq!(ct.state.is_settled(), rt.state.is_settled(), "step {step} ({op}) text settled state");
                        assert_eq!((ct.story_slot, ct.result_slot, &ct.media, &ct.links, &ct.frame_bytes), (rt.story_slot, rt.result_slot, &rt.media, &rt.links, &rt.frame_bytes), "step {step} ({op}) text bindings");
                    }
                    (Record::Path(cp), Record::Path(rp)) => {
                        assert_eq!(cp.balloon, rp.balloon, "step {step} ({op}) balloon");
                        assert_eq!(cp.unknown, rp.unknown, "step {step} ({op}) path unknown");
                    }
                    (Record::Opaque(co), Record::Opaque(ro)) => assert_eq!(co, ro, "step {step} ({op}) opaque"),
                    _ => {}
                }
            }
            for (cs, rs) in cv.slots().iter().zip(rv.slots().iter()) {
                match (cs, rs) {
                    (Slot::TextStory(a), Slot::TextStory(b)) | (Slot::TextResult(a), Slot::TextResult(b)) => {
                        assert_eq!(a.id(), b.id(), "step {step} ({op}) slot id");
                        assert_eq!(a.as_ref(), b.as_ref(), "step {step} ({op}) slot decoded bytes");
                        if let Some(ae) = a.encoded_if_ready() {
                            let be = b.encoded_if_ready().expect("reopened text slot must carry stored encoding");
                            assert_eq!((ae.encoding, ae.bytes.as_ref()), (be.encoding, be.bytes.as_ref()), "step {step} ({op}) slot encoded bytes");
                        }
                    }
                    (Slot::TextStory(a), Slot::Resource(b)) | (Slot::TextResult(a), Slot::Resource(b)) => {
                        assert_eq!(a.id(), b.id, "step {step} ({op}) unused text slot id");
                    }
                    (Slot::Resource(a), Slot::Resource(b)) => assert!(a.same_content(b), "step {step} ({op}) opaque slot"),
                    (Slot::Image(a), Slot::Image(b)) => assert_eq!(a.id(), b.id(), "step {step} ({op}) image slot"),
                    _ => panic!("step {step} ({op}) slot kind mismatch: {cs:?} vs {rs:?}"),
                }
            }
        }
        let cur_locked: BTreeMap<_, _> = cur.objects.iter().map(|(_, id, o)| (id, o)).collect();
        for (_, id, ro) in reopened.objects.iter() {
            let co = cur_locked[&id];
            assert_eq!(ro.vector.as_ref().map(|v| v.0.len()), co.vector.as_ref().map(|v| v.0.len()), "step {step} ({op}) locked chunk count");
            if let (Some(cv), Some(rv)) = (&co.vector, &ro.vector) {
                for ((cd, cb), (rd, rb)) in cv.0.iter().zip(rv.0.iter()) {
                    assert_eq!((cd, cb.id(), cb.as_ref()), (rd, rb.id(), rb.as_ref()), "step {step} ({op}) locked chunk bytes");
                }
                assert_eq!(cv.1.len(), rv.1.len(), "step {step} ({op}) locked slot count");
            }
        }
        if step % 64 == 0 {
            let mut seen_t = BTreeSet::new();
            let mut editable_text_bytes = 0u64;
            for (_, _, vo) in cur.vectors.iter() {
                for (_, rec) in vo.records() {
                    if let Record::Text(t) = rec {
                        for idx in [t.story_slot, t.result_slot] {
                            if let Some(Slot::TextStory(b) | Slot::TextResult(b)) = vo.slots().get(idx) && seen_t.insert(b.id()) {
                                editable_text_bytes += b.len() as u64;
                            }
                        }
                    }
                }
            }
            if editable_text_bytes > 0 {
                assert!(validate_drawing_text_budget_limit(cur.vectors.iter().map(|(_, _, v)| v), editable_text_bytes).is_ok(), "step {step} ({op}) exact budget must pass");
                assert!(validate_drawing_text_budget_limit(cur.vectors.iter().map(|(_, _, v)| v), editable_text_bytes - 1).is_err(), "step {step} ({op}) budget - 1 must fail");
                let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
                let dir = pollster::block_on(super::archive::Directory::read_async(&backing, &cancel, 262_144, crate::ProjectLimits::default().metadata_bytes)).unwrap();
                let mbytes = pollster::block_on(dir.read_member_async(&backing, &cancel, dir.member("manifest.json").unwrap(), crate::ProjectLimits::default().metadata_bytes as usize)).unwrap();
                let super::manifest::ManifestRead::Known(manifest) = super::manifest::Manifest::parse(&mbytes, &dir, Default::default()).unwrap() else { unreachable!() };
                let budget = crate::MemoryBudget::process();
                let mut reader = super::resources::ResourceReader::with_budget(&manifest, &backing, &cancel, Default::default(), budget.clone());
                pollster::block_on(reader.prepare_metadata()).unwrap();
                assert!(super::artwork_records::decode_with_layout_limit(&manifest, &mut reader, None, editable_text_bytes).is_ok(), "step {step} ({op}) reader exact budget must pass");
                let mut reader2 = super::resources::ResourceReader::with_budget(&manifest, &backing, &cancel, Default::default(), budget);
                pollster::block_on(reader2.prepare_metadata()).unwrap();
                assert!(matches!(super::artwork_records::decode_with_layout_limit(&manifest, &mut reader2, None, editable_text_bytes - 1), Err(DecodeError::Unsupported(_))), "step {step} ({op}) reader budget - 1 must fail");
                *budget_checks += 1;
            }
        }
    };

    let super::codec::OpenOutcome::Candidate { artwork: seeded_art, .. } = open_outcome(seeded_pkg.clone()) else {
        panic!("seeded drawing must open editable");
    };
    assert_eq!((seeded_art.vectors.iter().count(), seeded_art.objects.iter().count()), (5, 1));
    let seeded_doc_id = seeded_art.id;
    let first_story_id = seeded_art.vectors.iter().flat_map(|(_, _, v)| v.slots().iter()).find_map(|s| match s { Slot::TextStory(b) => Some(b.id()), _ => None }).unwrap();
    let locked_story_id = seeded_art.objects.iter().filter_map(|(_, _, o)| o.vector.as_ref()).flat_map(|pv| pv.1.iter()).find_map(|s| match s { Slot::Resource(r) if r.kind.as_ref() == "capy.text-story/1" => Some(r.id), _ => None }).unwrap();
    let paste_equal_doc = crate::Document::from_artwork(match open_outcome(seeded_pkg.clone()) { super::codec::OpenOutcome::Candidate { artwork, .. } => artwork, _ => unreachable!() }).unwrap();
    let paste_equal_snap = paste_equal_doc.snapshot();
    let paste_equal_layers: Vec<_> = paste_equal_doc.scene().order().to_vec();

    let make_paste_variant = |s_res: Resource<[u8]>| {
        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
            Arc::from([Slot::TextStory(s_res), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let mut doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
        let (occ, edit) = doc.create_vector_layer_edit("PasteVar", vo, None, 0).unwrap();
        doc.apply(edit).unwrap();
        (doc.snapshot(), vec![occ])
    };
    let s_raw_bytes = spec_s();
    let (paste_reenc_snap, paste_reenc_layers) = make_paste_variant(Resource::with_id_and_encoded(
        first_story_id, Arc::from(s_raw_bytes.clone()),
        crate::authored::EncodedBytes { encoding: crate::authored::ResourceEncoding::Raw, bytes: Arc::from(s_raw_bytes) },
    ));
    let mut s_diff_bytes = spec_s();
    s_diff_bytes[2] = b'Z';
    let (paste_diff_snap, paste_diff_layers) = make_paste_variant(Resource::with_id(first_story_id, Arc::from(s_diff_bytes)));
    let (paste_docid_snap, paste_docid_layers) = make_paste_variant(Resource::with_id(seeded_doc_id, Arc::from(spec_s())));
    let (paste_crc_locked_snap, paste_crc_locked_layers) = {
        let base = save_editor(&worked_text_editor());
        let pkg = rewrite_package(&base, |m, p| {
            let st = with_fields(&spec_s(), &[(1, 0, Some(b"Abuckeroo")), (5, 0, Some(&[1, 9, 0]))]);
            let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
            let old = vo["data"]["slots"][0]["ref"].clone();
            append_pack_resource(m, p, "capy.text-story/1", "raw", json!({}), &st);
            m["resources"].as_array_mut().unwrap().last_mut().unwrap()["id"] = json!(locked_story_id);
            let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["slots"][0] = json!({"ref": locked_story_id});
            m["resources"].as_array_mut().unwrap().retain(|r| r["id"] != old);
            let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &with_fields(&spec_r(), &[(8, 0, Some(&[1, 3, 0]))]));
            let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["slots"][1] = json!({"ref": rid});
        });
        let doc = crate::Document::from_artwork(match open_outcome(pkg) { super::codec::OpenOutcome::Candidate { artwork, .. } => artwork, _ => unreachable!() }).unwrap();
        let layers: Vec<_> = doc.scene().order().iter().copied().filter(|&h| matches!(doc.scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Objects(_))).collect();
        (doc.snapshot(), layers)
    };
    let paste_sources = [
        (&paste_equal_snap, &paste_equal_layers),
        (&paste_reenc_snap, &paste_reenc_layers),
        (&paste_diff_snap, &paste_diff_layers),
        (&paste_docid_snap, &paste_docid_layers),
        (&paste_crc_locked_snap, &paste_crc_locked_layers),
    ];

    let workers = if steps > 2_000 { 6 } else { 1 };
    let totals: Vec<[usize; 9]> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for worker in 0..workers {
            let start = steps * worker / workers;
            let end = steps * (worker + 1) / workers;
            let worker_steps = end - start;
            let seeded_art = &seeded_art;
            let paste_sources = &paste_sources;
            let verify_save_reopen = &verify_save_reopen;
            handles.push(scope.spawn(move || {
                let mut editor = crate::Editor::new(crate::Document::from_artwork(seeded_art.clone()).unwrap());
                let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ ((worker as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9)));
                let (mut accepted, mut refused, mut undos, mut redos) = (0usize, 0usize, 0usize, 0usize);
                let (mut pastes, mut linked_ops, mut merges, mut splits, mut budget_checks) = (0usize, 0usize, 0usize, 0usize, 0usize);
                if worker == 0 { verify_save_reopen(&editor, 0, "initial", &mut budget_checks); }
                let mut step = 0usize;

                while step < worker_steps {
                    if step > 0 && step % 500 == 0 {
                        editor = crate::Editor::new(crate::Document::from_artwork(seeded_art.clone()).unwrap());
                    }
                    let before = editor.document().artwork.clone();
                    let choice = rng.pick(100);
                    if choice < 18 && editor.undo_len() > 0 {
                        step += 1;
                        assert!(editor.undo().unwrap_or_else(|err| panic!("worker {worker} step {step} undo failed: {err:?}")));
                        undos += 1;
                        verify_save_reopen(&editor, step, "undo", &mut budget_checks);
                        continue;
                    }
                    if choice < 28 && editor.redo_len() > 0 {
                        step += 1;
                        assert!(editor.redo().unwrap_or_else(|err| panic!("worker {worker} step {step} redo failed: {err:?}")));
                        redos += 1;
                        verify_save_reopen(&editor, step, "redo", &mut budget_checks);
                        continue;
                    }
                    let vectors: Vec<_> = editor.document().artwork.vectors.iter().map(|(h, _, _)| h).collect();
                    if vectors.is_empty() {
                        step += 1;
                        assert!(editor.undo().unwrap());
                        undos += 1;
                        verify_save_reopen(&editor, step, "undo", &mut budget_checks);
                        continue;
                    }
                    let vh = vectors[rng.pick(vectors.len())];
                    let layer = editor.document().scene().vector_owner(vh).unwrap();
                    let v = editor.document().artwork.vectors.get(vh).unwrap().clone();
                    let (op_name, edit_res): (&str, Result<crate::Edit, crate::DocumentError>) = match rng.pick(20) {
                        0 => {
                            let paths: Vec<_> = v.paths().map(|(pos, p)| (pos, p.clone())).collect();
                            if paths.is_empty() { continue; }
                            let (pos, p) = &paths[rng.pick(paths.len())];
                            let style = if rng.pick(2) == 0 {
                                Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])
                            } else {
                                Style::default()
                            };
                            match v.with_paths([(*pos, p.with_style(Arc::new(style)))]) {
                                Ok(next) => ("restyle", editor.document().vector_object_edit(layer, next)),
                                Err(e) => ("restyle", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                            }
                        }
                        1 => {
                            let paths: Vec<_> = v.paths().map(|(pos, p)| (pos, p.clone())).collect();
                            if paths.is_empty() { continue; }
                            let (pos, p) = &paths[rng.pick(paths.len())];
                            let dx = (rng.pick(41) as f64) - 20.;
                            let dy = (rng.pick(41) as f64) - 20.;
                            match p.transformed(Affine64([1., 0., 0., 1., dx, dy]), true).and_then(|moved| v.with_paths([(*pos, moved)])) {
                                Ok(next) => ("move_path", editor.document().vector_object_edit(layer, next)),
                                Err(e) => ("move_path", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                            }
                        }
                        2 => {
                            let paths: Vec<_> = v.paths().map(|(pos, p)| (pos, p.clone())).collect();
                            if paths.is_empty() { continue; }
                            let (pos, p) = &paths[rng.pick(paths.len())];
                            let mut next_p = p.clone();
                            next_p.clip = if next_p.clip.is_none() { Some(Arc::new((rect_geo(0., 0., 12., 12.), FillRule::NonZero))) } else { None };
                            match v.with_paths([(*pos, next_p)]) {
                                Ok(next) => ("clip", editor.document().vector_object_edit(layer, next)),
                                Err(e) => ("clip", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                            }
                        }
                        3 => {
                            let recs: Vec<_> = v.records().filter(|(_, r)| matches!(r, Record::Path(_) | Record::Text(_))).map(|(pos, r)| (pos, r.clone())).collect();
                            if recs.is_empty() { continue; }
                            let (pos, r) = &recs[rng.pick(recs.len())];
                            let depth = if rng.pick(8) == 0 { 64 } else { 1 };
                            let mut ids = v.allocate_ids();
                            let mut wrapped = Vec::with_capacity(depth * 2 + 1);
                            for _ in 0..depth { wrapped.push(Record::Group(GroupItem::new(ids.next().unwrap()))); }
                            wrapped.push(r.clone());
                            for _ in 0..depth { wrapped.push(Record::End); }
                            let next = v.splice(BTreeMap::from([(*pos, wrapped)]));
                            ("group", editor.document().vector_object_edit(layer, next))
                        }
                        4 => {
                            let mut group_pos = None;
                            let mut depth = 0usize;
                            let mut end_pos = None;
                            for (pos, rec) in v.records() {
                                match rec {
                                    Record::Group(_) if group_pos.is_none() => { group_pos = Some(pos); depth = 1; }
                                    Record::Group(_) if group_pos.is_some() => depth += 1,
                                    Record::Opaque(o) if group_pos.is_some() && o.kind & 4 != 0 => depth += 1,
                                    Record::End if group_pos.is_some() => {
                                        depth -= 1;
                                        if depth == 0 { end_pos = Some(pos); break; }
                                    }
                                    _ => {}
                                }
                            }
                            let (Some(gp), Some(ep)) = (group_pos, end_pos) else { continue; };
                            let next = v.replace([(gp, None), (ep, None)]);
                            ("ungroup", editor.document().vector_object_edit(layer, next))
                        }
                        5 => {
                            let items: Vec<_> = v.records().filter(|(_, r)| matches!(r, Record::Path(_) | Record::Text(_) | Record::Opaque(_))).map(|(pos, _)| pos).collect();
                            if items.is_empty() { continue; }
                            let pos = items[rng.pick(items.len())];
                            let next = v.replace([(pos, None)]);
                            ("delete_item", editor.document().vector_object_edit(layer, next))
                        }
                        6 => {
                            let items: Vec<_> = v.records().filter(|(_, r)| matches!(r, Record::Path(_) | Record::Text(_))).map(|(_, r)| r.clone()).collect();
                            if items.is_empty() || v.record_count() > 24 { continue; }
                            let mut item = items[rng.pick(items.len())].clone();
                            let new_id = v.allocate_id();
                            match &mut item {
                                Record::Path(p) => p.id = new_id,
                                Record::Text(t) => t.id = new_id,
                                _ => unreachable!(),
                            }
                            let next = v.insert_back(vec![item]);
                            ("dup_item", editor.document().vector_object_edit(layer, next))
                        }
                        7 => {
                            if vectors.len() >= 5 { continue; }
                            ("dup_layer", editor.document().duplicate_layers_edit(&[layer], &editor.document().output().context).map(|(edit, _)| edit))
                        }
                        8 => {
                            let balloons: Vec<_> = v.paths().filter(|(_, p)| p.balloon.is_some()).map(|(pos, p)| (pos, p.clone())).collect();
                            if balloons.is_empty() { continue; }
                            let (pos, mut p) = balloons[rng.pick(balloons.len())].clone();
                            let b = Arc::make_mut(p.balloon.as_mut().unwrap());
                            if rng.pick(2) == 0 && b.bodies.len() < 5 {
                                let mut bodies = b.bodies.to_vec();
                                let mut extra = bodies[0].clone();
                                extra.key = b.next_key;
                                b.next_key += 1;
                                bodies.push(extra);
                                b.bodies = bodies.into_boxed_slice();
                            } else if b.bodies.len() > 1 {
                                let mut bodies = b.bodies.to_vec();
                                bodies.remove(rng.pick(bodies.len()));
                                b.bodies = bodies.into_boxed_slice();
                            }
                            match v.with_paths([(pos, p)]) {
                                Ok(next) => ("balloon_body", editor.document().vector_object_edit(layer, next)),
                                Err(e) => ("balloon_body", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                            }
                        }
                        9 => {
                            if v.slots().is_empty() { continue; }
                            let idx = rng.pick(v.slots().len());
                            let mut sl = v.slots().to_vec();
                            match &sl[idx] {
                                Slot::TextStory(b) => {
                                    sl[idx] = match rng.pick(3) {
                                        0 => Slot::TextStory(Resource::with_id(b.id(), Arc::from(b.as_ref()))),
                                        1 => Slot::TextStory(Resource::with_id_and_encoded(b.id(), Arc::from(b.as_ref()), crate::authored::EncodedBytes { encoding: crate::authored::ResourceEncoding::Raw, bytes: Arc::from(b.as_ref()) })),
                                        _ => Slot::TextStory(r9_deflate(b.to_vec())),
                                    };
                                }
                                Slot::TextResult(b) => {
                                    sl[idx] = match rng.pick(3) {
                                        0 => Slot::TextResult(Resource::with_id(b.id(), Arc::from(b.as_ref()))),
                                        1 => Slot::TextResult(Resource::with_id_and_encoded(b.id(), Arc::from(b.as_ref()), crate::authored::EncodedBytes { encoding: crate::authored::ResourceEncoding::Raw, bytes: Arc::from(b.as_ref()) })),
                                        _ => Slot::TextResult(r9_deflate(b.to_vec())),
                                    };
                                }
                                _ => continue,
                            }
                            let next = VectorObject::with_slots(v.chunks().to_vec(), sl.into());
                            ("slot_mutate", editor.document().vector_object_edit(layer, next))
                        }
                        10 => {
                            if vectors.len() >= 7 { continue; }
                            let (snap, layers) = paste_sources[rng.pick(paste_sources.len())];
                            let src_layer = layers[rng.pick(layers.len())];
                            ("paste_layer", editor.import_layers_edit(snap, &[src_layer], None, 0, [0, 0]).map(|(edit, _)| edit))
                        }
                        11 => {
                            if vectors.len() <= 2 { continue; }
                            ("delete_layer", editor.document().delete_layers_edit(&[layer]))
                        }
                        12 => {
                            let dx = (rng.pick(21) as f64) - 10.;
                            match v.with_transform(Affine64([1., 0., 0., 1., dx, 0.])) {
                                Ok(next) => ("layer_transform", editor.document().vector_object_edit(layer, next)),
                                Err(e) => ("layer_transform", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                            }
                        }
                        13 => {
                            let mut linked = Vec::new();
                            for &ovh in &vectors {
                                let olayer = editor.document().scene().vector_owner(ovh).unwrap();
                                let ov = editor.document().artwork.vectors.get(ovh).unwrap();
                                for (tpos, r) in ov.records() {
                                    if let Some(t) = r.text() && !t.state().is_settled() && !t.links.is_empty() {
                                        linked.push((olayer, ov.clone(), tpos, t.clone()));
                                    }
                                }
                            }
                            if linked.is_empty() { continue; }
                            let (llayer, lv, tpos, t) = &linked[rng.pick(linked.len())];
                            let Some(ppos) = lv.find(t.links[0]) else { continue; };
                            let Some(p) = lv.record(ppos).and_then(Record::path) else { continue; };
                            match rng.pick(3) {
                                0 => {
                                    let ang = ((rng.pick(9) as f64) - 4.) * 0.25;
                                    let sc = [0.5, 1.0, 1.5, 2.0][rng.pick(4)];
                                    let m = Affine64([sc * ang.cos(), sc * ang.sin(), -sc * ang.sin(), sc * ang.cos(), (rng.pick(11) as f64) - 5., (rng.pick(11) as f64) - 5.]);
                                    match p.transformed(m, true) {
                                        Ok(mp) => {
                                            let mut mt = t.clone();
                                            mt.placement = m.compose(mt.placement);
                                            let next = lv.replace([(*tpos, Some(Record::Text(Box::new(mt)))), (ppos, Some(Record::Path(mp)))]);
                                            ("move_linked_together", editor.document().vector_object_edit(*llayer, next))
                                        }
                                        Err(e) => ("move_linked_together", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                                    }
                                }
                                1 => {
                                    match p.transformed(Affine64([1., 0., 0., 1., 7., -3.]), true).and_then(|mp| lv.with_paths([(ppos, mp)])) {
                                        Ok(next) => ("move_linked_path_only", editor.document().vector_object_edit(*llayer, next)),
                                        Err(e) => ("move_linked_path_only", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                                    }
                                }
                                _ => {
                                    let m = if rng.pick(2) == 0 { Affine64([-1., 0., 0., 1., 20., 0.]) } else { Affine64([2., 0., 0., 1., 0., 0.]) };
                                    match p.transformed(m, true) {
                                        Ok(mp) => {
                                            let mut mt = t.clone();
                                            mt.placement = m.compose(mt.placement);
                                            let next = lv.replace([(*tpos, Some(Record::Text(Box::new(mt)))), (ppos, Some(Record::Path(mp)))]);
                                            ("move_linked_bad_affine", editor.document().vector_object_edit(*llayer, next))
                                        }
                                        Err(e) => ("move_linked_bad_affine", Err(crate::DocumentError::InvalidArtwork(e.into()))),
                                    }
                                }
                            }
                        }
                        14 => {
                            let order = editor.document().scene().order();
                            let pair = order.windows(2).find_map(|w| {
                                let (top, bot) = (w[0], w[1]);
                                let (Some(tv), Some(bv)) = (editor.document().scene().vector_layer(top), editor.document().scene().vector_layer(bot)) else { return None; };
                                (tv.slots().is_empty() && bv.slots().is_empty() && !tv.uses_newer_required() && !bv.uses_newer_required()).then_some(top)
                            });
                            let Some(upper) = pair else { continue; };
                            let mut doc = editor.document().clone();
                            doc.working.occurrence = Some(upper);
                            doc.working.layer_selection = BTreeSet::from([upper]);
                            doc.working.layer_anchor = Some(upper);
                            match doc.vector_merge_down() {
                                Some(edits) => ("merge_down", Ok(crate::Edit::Batch(edits))),
                                None => continue,
                            }
                        }
                        15 => {
                            if v.record_count() > 28 { continue; }
                            let mut ids = v.allocate_ids();
                            let mut recs = Vec::new();
                            for k in 0..3u8 {
                                let mut p = PathItem::new(ids.next().unwrap(), Arc::new(rect_geo(f64::from(k) * 5., 0., 4., 4.)), Arc::new(Style::default()));
                                p.unknown = Some(Arc::from([crate::authored::vector::UnknownProperty { tag: vector_records::tag_word(99, crate::authored::vector::IGNORABLE | crate::authored::vector::COPY_SAFE, vector_records::ValueClass::Data), value: vec![k; 2048].into() }]));
                                recs.push(Record::Path(p));
                            }
                            let split_chunks = crate::authored::vector::pack_with_limit(recs.clone(), 3072);
                            assert!(split_chunks.len() >= 2, "pack_with_limit must split records exceeding wire budget");
                            for ch in &split_chunks {
                                assert!(ch.wire_len() <= 3072);
                                assert_eq!(ch.wire_len(), vector_records::encode_chunk(ch).len());
                            }
                            let next = v.insert_back(recs);
                            ("chunk_wire_split", editor.document().vector_object_edit(layer, next))
                        }
                        16 => {
                            let linked: Vec<_> = v.records().filter_map(|(pos, r)| r.text().filter(|t| !t.state().is_settled() && !t.links.is_empty()).map(|t| (pos, t.clone()))).collect();
                            let paths: Vec<_> = v.paths().map(|(_, p)| p.id).collect();
                            if linked.is_empty() || paths.len() < 2 { continue; }
                            let (tpos, mut t) = linked[rng.pick(linked.len())].clone();
                            let other = paths.iter().copied().find(|&id| id != t.links[0]).unwrap_or(paths[0]);
                            t.links[0] = other;
                            ("retarget_v22", editor.document().vector_object_edit(layer, v.replace([(tpos, Some(Record::Text(Box::new(t))))])))
                        }
                        17 => {
                            let linked: Vec<_> = v.records().filter_map(|(pos, r)| r.text().filter(|t| !t.state().is_settled() && !t.links.is_empty()).map(|t| (pos, t.clone()))).collect();
                            if linked.is_empty() { continue; }
                            let (tpos, mut t) = linked[rng.pick(linked.len())].clone();
                            let new_part = [0u64, 1, 2][rng.pick(3)];
                            let f = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: new_part }]), padding: Padding::Disk(0.) }]);
                            t.frame_bytes = super::text_frame::encode_frame(&f).into();
                            ("change_part_key", editor.document().vector_object_edit(layer, v.replace([(tpos, Some(Record::Text(Box::new(t))))])))
                        }
                        18 => {
                            let groups: Vec<_> = v.records().filter_map(|(pos, r)| r.group().map(|g| (pos, g.clone()))).collect();
                            if !groups.is_empty() && rng.pick(2) == 0 {
                                let (gpos, mut g) = groups[rng.pick(groups.len())].clone();
                                g.clip = if g.clip.is_none() { Some(Arc::new((rect_geo(1., 1., 15., 15.), FillRule::NonZero))) } else { None };
                                ("cut_parent_group", editor.document().vector_object_edit(layer, v.replace([(gpos, Some(Record::Group(g)))])))
                            } else {
                                let paths: Vec<_> = v.paths().map(|(pos, p)| (pos, p.clone())).collect();
                                if paths.is_empty() { continue; }
                                let (ppos, p) = paths[rng.pick(paths.len())].clone();
                                let mut g = GroupItem::new(v.allocate_id());
                                g.clip = Some(Arc::new((rect_geo(2., 2., 18., 18.), FillRule::NonZero)));
                                ("cut_parent_group", editor.document().vector_object_edit(layer, v.splice(BTreeMap::from([(ppos, vec![Record::Group(g), Record::Path(p), Record::End])]))))
                            }
                        }
                        _ => {
                            if vectors.len() + editor.document().artwork.objects.iter().count() >= 8 { continue; }
                            let idx = if rng.pick(2) == 0 { 2 } else { 4 };
                            let (snap, layers) = paste_sources[idx];
                            let src_layer = layers[rng.pick(layers.len())];
                            ("paste_collide", editor.import_layers_edit(snap, &[src_layer], None, 0, [0, 0]).map(|(edit, _)| edit))
                        }
                    };

                    step += 1;
                    match op_name {
                        "paste_layer" | "paste_collide" => pastes += 1,
                        "move_linked_together" | "move_linked_path_only" | "move_linked_bad_affine" | "retarget_v22" | "change_part_key" | "cut_parent_group" => linked_ops += 1,
                        "merge_down" => merges += 1,
                        "chunk_wire_split" => splits += 1,
                        _ => {}
                    }
                    match edit_res.and_then(|edit| editor.perform(edit)) {
                        Ok(()) => {
                            accepted += 1;
                            verify_save_reopen(&editor, step, op_name, &mut budget_checks);
                        }
                        Err(_) => {
                            refused += 1;
                            assert_eq!(editor.document().artwork, before, "worker {worker} step {step} ({op_name}) refused edit mutated artwork");
                        }
                    }
                }
                [accepted, refused, undos, redos, pastes, linked_ops, merges, splits, budget_checks]
            }));
        }
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut sum = [0usize; 9];
    for t in totals { for i in 0..9 { sum[i] += t[i]; } }
    let [accepted, refused, undos, redos, pastes, linked_ops, merges, splits, budget_checks] = sum;
    assert!(accepted > 0 && refused > 0 && undos > 0 && redos > 0 && pastes > 0 && linked_ops > 0 && splits > 0 && budget_checks > 0 && (steps < 1_000 || merges > 0), "steps={steps} sum={sum:?}");
    eprintln!("invariant_steps={steps} accepted={accepted} refused={refused} undos={undos} redos={redos} pastes={pastes} linked_ops={linked_ops} merges={merges} splits={splits} budget_checks={budget_checks}");
}

#[test]
fn r10_case1_chunk_wire_size_splits_and_refuses_oversize() {
    let big_f: Arc<[u8]> = {
        let mut f = spec_f();
        let pad = (16usize << 20) - f.len() - 6;
        f.extend(attr(31, 0, &vec![0u8; pad]));
        assert!(f.len() <= MAX_FRAME_BYTES && f.len() > (15 << 20));
        f.into()
    };
    let s_res = Resource::from(spec_s());
    let r_res = Resource::from(spec_r());
    let make_title = |id: u64| Record::Text(Box::new(TextItem::new(ItemId(id), 0, 1, big_f.clone())));
    let p5 = PathItem::new(ItemId(5), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()));
    let c0 = Resource::new(Arc::new(VectorChunk::new(vec![make_title(1), make_title(2), make_title(3)])));
    let c1 = Resource::new(Arc::new(VectorChunk::new(vec![make_title(4), Record::Path(p5.clone())])));
    let vo = VectorObject::with_slots(vec![c0, c1], Arc::from([Slot::TextStory(s_res), Slot::TextResult(r_res)]))
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let pkg = save_editor(&r9_editor(vo));
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("four.capy must open editable") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());

    let v = r9_first_vo(&e);
    let mut hidden_p5 = p5.clone();
    hidden_p5.hidden = true;
    let after_hide = v.with_paths([(v.find(ItemId(5)).unwrap(), hidden_p5)]).unwrap();
    assert!(after_hide.chunks().iter().all(|c| vector_records::encode_chunk(c).len() <= vector_records::MAX_CHUNK_BYTES), "hiding #5 must not join chunks past 64 MiB");
    r9_apply(&mut e, after_hide).unwrap();
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }), "after hiding #5 must reopen editable");
    assert!(e.undo().unwrap());

    let v = r9_first_vo(&e);
    let after_del = v.replace([(v.find(ItemId(5)).unwrap(), None)]);
    assert!(after_del.chunks().iter().all(|c| vector_records::encode_chunk(c).len() <= vector_records::MAX_CHUNK_BYTES), "deleting #5 must not join chunks past 64 MiB");
    r9_apply(&mut e, after_del).unwrap();
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }), "after deleting #5 must reopen editable");

    let huge_props: Arc<[u8]> = vec![0u8; vector_records::MAX_CHUNK_BYTES - 7].into();
    let huge_opaque = Record::Opaque(crate::authored::vector::OpaqueRecord { kind: (99 << 4) | 1, id: 1, properties: huge_props });
    let exact_vo = VectorObject::from_records(vec![huge_opaque]);
    assert!(vector_records::encode_chunk(&exact_vo.chunks()[0]).len() <= vector_records::MAX_CHUNK_BYTES);
    let appended = exact_vo.insert_back(vec![Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 5., 5.)), Arc::new(Style::default())))]);
    assert_eq!(appended.chunks().len(), 2, "appending to an exact 64 MiB record must split into two chunks");
    assert!(appended.chunks().iter().all(|c| vector_records::encode_chunk(c).len() <= vector_records::MAX_CHUNK_BYTES));

    let too_big_opaque = Record::Opaque(crate::authored::vector::OpaqueRecord { kind: (99 << 4) | 1, id: 1, properties: vec![0u8; vector_records::MAX_CHUNK_BYTES].into() });
    let bad_vo = VectorObject::from_records(vec![too_big_opaque]);
    assert!(bad_vo.validate().is_err(), "single record over 64 MiB must be refused");
}

#[test]
fn r10_case2_text_budget_locked_sibling_history_and_recovery() {
    let base_s = spec_s();
    let each_r_len = ((512usize << 20) - base_s.len()) / 8;
    let pad_len = each_r_len - spec_r().len() - 6;
    let mut big_r = spec_r();
    big_r.extend(attr(31, 1, &vec![0u8; pad_len]));
    let diff = each_r_len - big_r.len();
    let mut big_r_last = spec_r();
    big_r_last.extend(attr(31, 1, &vec![0u8; pad_len + diff + ((512usize << 20) - base_s.len() - each_r_len * 8)]));
    let r_z = r9_deflate(big_r);
    let mut slots: Vec<Slot> = vec![Slot::TextStory(r9_deflate(base_s))];
    let mut records = Vec::new();
    for i in 0..8usize {
        let res = if i < 7 { r_z.alias(PortableId::random()) } else { r9_deflate(big_r_last.clone()) };
        slots.push(Slot::TextResult(res));
        records.push(Record::Text(Box::new(TextItem::new(ItemId(i as u64 + 1), 0, i + 1, spec_f().into()))));
    }
    let full_vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), slots.into())
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let bound_pkg = save_editor(&r9_editor(full_vo));
    let super::codec::OpenOutcome::Candidate { artwork: bound_art, .. } = open_outcome(bound_pkg) else { panic!("exact 512 MiB must open") };

    let base_pkg = save_editor(&worked_text_editor());
    let locked_pkg = rewrite_package(&base_pkg, |manifest, pack| {
        let bad_r_id = append_pack_resource(manifest, pack, "capy.text-result/1", "raw", json!({}), &[0u8]);
        let old_r_id = manifest["resources"].as_array().unwrap().iter()
            .find(|r| r["type"] == "capy.text-result/1" && r["id"] != json!(bad_r_id))
            .unwrap()["id"].clone();
        for obj in manifest["objects"].as_array_mut().unwrap() {
            if obj["type"] == "capy.vector-object/1"
                && let Some(slots) = obj["data"]["slots"].as_array_mut()
            {
                for s in slots {
                    if s["ref"] == old_r_id { s["ref"] = json!(bad_r_id); }
                }
            }
        }
        manifest["resources"].as_array_mut().unwrap().retain(|r| r["id"] != old_r_id);
    });
    let super::codec::OpenOutcome::Candidate { artwork: locked_art, .. } = open_outcome(locked_pkg) else { panic!("broken R with fallback must open locked") };
    assert_eq!(locked_art.objects.iter().count(), 1);
    let locked_doc = crate::Document::from_artwork(locked_art).unwrap();
    let locked_occ = locked_doc.scene().order().iter().copied().find(|&h| matches!(locked_doc.scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Objects(_))).unwrap();

    let mut e = crate::Editor::new(crate::Document::from_artwork(bound_art.clone()).unwrap());
    let (paste_locked, _) = e.document().import_layers_edit(&locked_doc.snapshot(), &[locked_occ], None, 0, [0, 0]).unwrap();
    e.perform(paste_locked).unwrap();
    let locked_plus_pkg = save_editor(&e);
    let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(locked_plus_pkg) else {
        panic!("locked sibling beside 512 MiB editable text must reopen editable regardless of order");
    };
    assert_eq!((reopened.vectors.iter().count(), reopened.objects.iter().count()), (1, 1));

    let mut e2 = crate::Editor::new(crate::Document::from_artwork(bound_art).unwrap());
    let big_layer = e2.document().scene().order().iter().copied().find(|&h| e2.document().scene().vector_layer(h).is_some()).unwrap();
    let del = e2.document().delete_layers_edit(&[big_layer]).unwrap();
    e2.perform(del).unwrap();
    let small_doc = worked_text_editor().document().clone();
    let small_occ = small_doc.scene().order().iter().copied().find(|&h| small_doc.scene().vector_layer(h).is_some()).unwrap();
    let (paste_small, _) = e2.document().import_layers_edit(&small_doc.snapshot(), &[small_occ], None, 0, [0, 0]).unwrap();
    e2.perform(paste_small).expect("deleting 512 MiB layer then pasting small text must succeed even with undo history");
    assert!(e2.undo().unwrap());
    assert!(e2.undo().unwrap());
    assert!(e2.redo().unwrap());
    assert!(e2.redo().unwrap());

    let mut e3 = worked_text_editor();
    let l3 = e3.document().scene().order().iter().copied().find(|&h| e3.document().scene().vector_layer(h).is_some()).unwrap();
    for step in 1..=6u64 {
        let mut big_s = spec_s();
        let pad = 256 * 1024;
        big_s.extend(attr(31, 0, &vec![step as u8; pad]));
        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(step + 1), 0, 1, spec_f().into())))]).chunks().to_vec(),
            Arc::from([Slot::TextStory(Resource::from(big_s)), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let edit = e3.document().vector_object_edit(l3, vo).unwrap();
        e3.perform(edit).unwrap();
    }
    let small_vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(99), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let small_edit = e3.document().vector_object_edit(l3, small_vo).unwrap();
    e3.perform(small_edit).unwrap();

    let cancel = AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("capy-r10-recovery-{}", PortableId::random()));
    let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
    let capture = e3.capture_session(e3.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store.checkpoint(&capture, json!({}).into(), &cancel)).unwrap();
    let budget = crate::MemoryBudget::with_facts(crate::MemoryFacts { override_bytes: Some(1 << 30), ..Default::default() });
    let headroom = budget.import_headroom_bytes();
    let _drain = budget.admit_import(headroom.saturating_sub(640 * 1024)).unwrap();
    let (offer, recovered) = recovered(&mut store, &budget);
    let _ = std::fs::remove_dir_all(&dir);
    let undo = Steps { kept: recovered.editor.undo_len(), total: e3.undo_len() };
    assert_eq!(offer.unwrap(), CopyOffer { undo, ..Default::default() });
    assert_eq!(recovered.editor.document().artwork, e3.document().artwork);
    assert!(recovered.editor.can_undo(), "newest undo steps that fit should still be recovered");
    assert!(recovered.editor.undo_len() < e3.undo_len(), "oldest undo steps exceeding budget must be dropped");
}

#[test]
fn r10_case3_linked_path_carries_balloon_and_guards_editable_text() {
    let sb = spec_s();
    let rb = spec_r();
    let balloon = BalloonRecipe {
        next_key: 4,
        bodies: Box::new([
            BalloonBody { key: 1, frame: [10., 20., 80., 50.], rotation: 0.25, pin: [50., 45.], scale: 1.0, kind: BalloonBodyKind::RoundedRect([6., 6., 6., 6.]) },
            BalloonBody { key: 2, frame: [100., 20., 60., 40.], rotation: 0.0, pin: [130., 40.], scale: 1.0, kind: BalloonBodyKind::Drawn { geometry: Arc::new(rect_geo(100., 20., 60., 40.)), rule: FillRule::NonZero } },
        ]),
        tails: Box::new([
            BalloonTail {
                key: 3, body_key: 1, attach: 0.5,
                centerline: Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([50., 70.]), Anchor::corner([50., 95.])], false)]).unwrap()),
                base_width: 12.0,
                kind: BalloonTailKind::Link { other_body: 2, other_attach: 0.25, other_width: 8.0 },
            },
        ]),
    };
    let mut path = PathItem::new(ItemId(2), Arc::new(rect_geo(10., 20., 80., 50.)), Arc::new(Style::default()));
    path.balloon = Some(Arc::new(balloon.clone()));
    let frame = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(4.) }]);
    let fb: Arc<[u8]> = super::text_frame::encode_frame(&frame).into();
    let mut t = TextItem::new(ItemId(1), 0, 1, fb.clone());
    t.links = Box::new([ItemId(2)]);
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t)), Record::Path(path.clone())]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(sb)), Slot::TextResult(Resource::from(rb))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let pkg = save_editor(&r9_editor(vo));
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("linked balloon drawing must open editable") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());

    let v = r9_first_vo(&e);
    assert!(!v.record(v.find(ItemId(1)).unwrap()).unwrap().text().unwrap().state.is_settled());

    let only_path_moved = v.transform_paths(&[v.find(ItemId(2)).unwrap()], Affine64([1., 0., 0., 1., 20., 0.]), true).unwrap();
    assert!(only_path_moved.record(only_path_moved.find(ItemId(2)).unwrap()).unwrap().path().unwrap().balloon.is_some(), "PathItem::transformed must carry balloon recipe on translation");
    assert!(r9_apply(&mut e, only_path_moved).is_err(), "translating linked path alone without moving editable text or new R must be refused");

    let v = r9_first_vo(&e);
    let cuts = BTreeMap::from([(ItemId(2), BTreeSet::from([crate::authored::vector::AnchorRef { subpath: 0, anchor: 1 }, crate::authored::vector::AnchorRef { subpath: 0, anchor: 3 }]))]);
    let ppos = v.find(ItemId(2)).unwrap();
    let raw_pieces = v.record(ppos).unwrap().path().unwrap().split_at(&cuts[&ItemId(2)]).unwrap();
    let raw_split = v.splice(BTreeMap::from([(ppos, raw_pieces.into_iter().enumerate().map(|(i, mut p)| { if i > 0 { p.id = ItemId(10 + i as u64); } Record::Path(p) }).collect())]));
    assert!(r9_apply(&mut e, raw_split).is_err(), "splitting linked balloon path without detaching must be refused");
    if let Ok(Some((split_vo, _))) = v.split_paths(&cuts) {
        let mut detached_e = crate::Editor::new(e.document().clone());
        r9_apply(&mut detached_e, split_vo).expect("split_paths detaches linked balloon into owned snapshot");
    }

    let v = r9_first_vo(&e);
    let flip = Affine64([-1., 0., 0., 1., 100., 0.]);
    let uneven = Affine64([2., 0., 0., 1., 0., 0.]);
    for bad_m in [flip, uneven] {
        let moved_p = v.record(v.find(ItemId(2)).unwrap()).unwrap().path().unwrap().transformed(bad_m, true).unwrap();
        let mut moved_t = v.record(v.find(ItemId(1)).unwrap()).unwrap().text().unwrap().clone();
        moved_t.placement = bad_m.compose(moved_t.placement);
        let next = v.replace([(v.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(moved_t)))), (v.find(ItemId(2)).unwrap(), Some(Record::Path(moved_p)))]);
        assert!(r9_apply(&mut e, next).is_err(), "flip or uneven scale of linked balloon must be refused");
    }

    let v = r9_first_vo(&e);
    let angle = 0.5_f64;
    let s = 2.0_f64;
    let sim = Affine64([s * angle.cos(), s * angle.sin(), -s * angle.sin(), s * angle.cos(), 30., -15.]);
    let moved_p = v.record(v.find(ItemId(2)).unwrap()).unwrap().path().unwrap().transformed(sim, true).unwrap();
    let mb = moved_p.balloon.as_ref().expect("proper similarity must carry balloon recipe");
    assert!((mb.bodies[0].rotation - (0.25 + angle)).abs() < 1e-9);
    assert!((mb.bodies[0].frame[2] - 160.0).abs() < 1e-9);
    assert!((mb.tails[0].base_width - 24.0).abs() < 1e-9);
    let mut moved_t = v.record(v.find(ItemId(1)).unwrap()).unwrap().text().unwrap().clone();
    moved_t.placement = sim.compose(moved_t.placement);
    let together = v.replace([(v.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(moved_t)))), (v.find(ItemId(2)).unwrap(), Some(Record::Path(moved_p)))]);
    r9_apply(&mut e, together).expect("moving linked balloon and editable text together by same similarity must succeed");
    let super::codec::OpenOutcome::Candidate { artwork: reopened, .. } = open_outcome(save_editor(&e)) else { panic!("must reopen editable") };
    let rv = reopened.vectors.iter().next().unwrap().2;
    assert!(!rv.record(rv.find(ItemId(1)).unwrap()).unwrap().text().unwrap().state.is_settled());
    assert!(rv.record(rv.find(ItemId(2)).unwrap()).unwrap().path().unwrap().balloon.is_some());
}

#[test]
fn r10_case4_cannot_swap_text_slots_or_forge_editable_state() {
    let mut e = worked_text_editor();
    let v = r9_first_vo(&e);
    let mut swapped = v.record(v.find(ItemId(1)).unwrap()).unwrap().text().unwrap().clone();
    swapped.result_slot = swapped.story_slot;
    let bad = v.replace([(v.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(swapped))))]);
    assert!(r9_apply(&mut e, bad).is_err(), "pointing V16 at V15 slot must be refused");

    let v = r9_first_vo(&e);
    let mut swapped_sr = v.record(v.find(ItemId(1)).unwrap()).unwrap().text().unwrap().clone();
    std::mem::swap(&mut swapped_sr.story_slot, &mut swapped_sr.result_slot);
    let bad_sr = v.replace([(v.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(swapped_sr))))]);
    assert!(r9_apply(&mut e, bad_sr).is_err(), "swapping S and R slots must be refused");
}

#[test]
fn r10_case5_same_frozen_bytes_requires_equal_id_before_owner() {
    let s_base = Resource::from(spec_s());
    let r_base = Resource::from(spec_r());
    let s_alias = s_base.alias(PortableId::random());
    let r_alias = r_base.alias(PortableId::random());
    assert!(s_base.same_owner(&s_alias) && s_base.id() != s_alias.id());
    let bad_f: Arc<[u8]> = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[40., 20.])), &attr(99, 0, &[1])]).into();
    let t1 = TextItem::new(ItemId(1), 0, 1, bad_f.clone());
    let t2 = TextItem::new(ItemId(2), 2, 3, bad_f);
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(t1)), Record::Text(Box::new(t2))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s_base), Slot::TextResult(r_base), Slot::TextStory(s_alias.clone()), Slot::TextResult(r_alias)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let pkg = save_editor(&r9_editor(vo));
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("packalias drawing must open editable") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let v = r9_first_vo(&e);
    let mut new_slots = v.slots().to_vec();
    new_slots[0] = new_slots[2].clone();
    let mutated = VectorObject::with_slots(v.chunks().to_vec(), new_slots.into()).with_next_item(v.next_item());
    assert!(r9_apply(&mut e, mutated).is_err(), "rebinding settled slot 0 to distinct aliased resource ID in slot 2 must be refused");
}

#[test]
fn r10_case6_merge_down_allocates_fresh_sequential_ids_after_deletions() {
    for upper_id in [3u64, 18, u64::MAX - 1] {
        let base_vo = VectorObject::from_records(vec![
            Record::Path(PathItem::new(ItemId(1), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()))),
            Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(15., 0., 10., 10.)), Arc::new(Style::default()))),
        ]).with_next_item(4);
        let upper_vo = VectorObject::from_records(vec![
            Record::Path(PathItem::new(ItemId(upper_id), Arc::new(rect_geo(30., 0., 10., 10.)), Arc::new(Style::default()))),
        ]);
        let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
        let mut e = crate::Editor::new(doc);
        let (_, add_base) = e.document().create_vector_layer_edit("Base", base_vo, None, 0).unwrap();
        e.perform(add_base).unwrap();
        let (upper_occ, add_upper) = e.document().create_vector_layer_edit("Upper", upper_vo, None, 0).unwrap();
        e.perform(add_upper).unwrap();
        let mut working = e.document().working.clone();
        working.occurrence = Some(upper_occ);
        working.layer_selection = BTreeSet::from([upper_occ]);
        working.layer_anchor = Some(upper_occ);
        e.perform(crate::Edit::Working(working)).unwrap();
        let edits = e.document().vector_merge_down().expect("plain upper vector must merge down");
        e.perform(crate::Edit::Batch(edits)).unwrap();
        let merged = r9_first_vo(&e);
        assert!(merged.contains(ItemId(4)), "upper_id={upper_id} must become fresh sequential ID #4");
        assert!(!merged.contains(ItemId(3)), "upper_id={upper_id} must not reuse deleted ID #3");
        assert_eq!(merged.next_item(), 5, "upper_id={upper_id} must advance next_item to 5");
    }
}

#[test]
fn r10_case7_paste_remaps_conflicting_resource_ids_and_shares_equal() {
    let shared_s_id = PortableId::random();
    let s_raw_bytes = spec_s();
    let s_raw: Resource<[u8]> = Resource::with_id_and_encoded(
        shared_s_id,
        Arc::from(s_raw_bytes.clone()),
        crate::authored::EncodedBytes { encoding: crate::authored::ResourceEncoding::Raw, bytes: Arc::from(s_raw_bytes.clone()) },
    );
    let s_deflate = r9_deflate(s_raw_bytes.clone()).alias(shared_s_id);
    let mut s_diff_bytes = spec_s();
    s_diff_bytes[2] = b'B';
    let s_diff = Resource::with_id(shared_s_id, Arc::from(s_diff_bytes));

    let make_doc_with_s = |s_res: Resource<[u8]>, doc_id: PortableId| {
        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
            Arc::from([Slot::TextStory(s_res), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let mut doc = crate::Document::new(doc_id, 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
        let (occ, edit) = doc.create_vector_layer_edit("Title", vo, None, 0).unwrap();
        doc.apply(edit).unwrap();
        (doc, occ)
    };

    let (dst_doc, _) = make_doc_with_s(s_raw.clone(), PortableId::random());
    let dst_id = dst_doc.artwork.id;

    let (src_deflate, src_deflate_occ) = make_doc_with_s(s_deflate, PortableId::random());
    let mut e = crate::Editor::new(dst_doc.clone());
    let (edit, _) = e.document().import_layers_edit(&src_deflate.snapshot(), &[src_deflate_occ], None, 0, [0, 0]).expect("same S ID with DEFLATE vs raw must remap and paste");
    e.perform(edit).unwrap();
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));

    let (src_diff, src_diff_occ) = make_doc_with_s(s_diff, PortableId::random());
    let mut e2 = crate::Editor::new(dst_doc.clone());
    let (edit2, _) = e2.document().import_layers_edit(&src_diff.snapshot(), &[src_diff_occ], None, 0, [0, 0]).expect("same S ID with different bytes must remap and paste");
    e2.perform(edit2).unwrap();
    assert!(matches!(open_outcome(save_editor(&e2)), super::codec::OpenOutcome::Candidate { .. }));

    let s_hits_doc_id = Resource::with_id(dst_id, Arc::from(spec_s()));
    let (src_doc_hit, src_doc_hit_occ) = make_doc_with_s(s_hits_doc_id, PortableId::random());
    let mut e3 = crate::Editor::new(dst_doc.clone());
    let (edit3, _) = e3.document().import_layers_edit(&src_doc_hit.snapshot(), &[src_doc_hit_occ], None, 0, [0, 0]).expect("incoming resource ID matching destination document ID must remap and paste");
    e3.perform(edit3).unwrap();
    assert!(matches!(open_outcome(save_editor(&e3)), super::codec::OpenOutcome::Candidate { .. }));

    let (src_equal, src_equal_occ) = make_doc_with_s(s_raw, PortableId::random());
    let mut e4 = crate::Editor::new(dst_doc);
    let before_story_ids: BTreeSet<_> = e4.document().artwork.vectors.iter().flat_map(|(_, _, v)| v.slots().iter()).filter_map(|s| match s { Slot::TextStory(b) => Some(b.id()), _ => None }).collect();
    let (edit4, _) = e4.document().import_layers_edit(&src_equal.snapshot(), &[src_equal_occ], None, 0, [0, 0]).unwrap();
    e4.perform(edit4).unwrap();
    let after_story_ids: BTreeSet<_> = e4.document().artwork.vectors.iter().flat_map(|(_, _, v)| v.slots().iter()).filter_map(|s| match s { Slot::TextStory(b) => Some(b.id()), _ => None }).collect();
    assert_eq!(before_story_ids, after_story_ids, "pasting equal stored resource must share ID without duplicating");
}

#[test]
fn r10_case8_c23_stand_in_decodes_cleanly() {
    let d0 = attr(1, 0, &seq(&[&blob(b"Lato")]));
    let d1 = attr(1, 0, &seq(&[&blob(b"Carlito")]));
    let c23 = cat(&[
        &u(1),
        &q(&[1.12, 1.0]),
        &seq(&[&cat(&[b"wght", &h(500.0)])]),
        &seq(&[&cat(&[b"kern", &u(1)])]),
        &[1],
        &[1], &blob(b"en-US"),
        &[1, 1],
    ]);
    let c0 = cat(&[&attr(1, 0, &u(0)), &attr(2, 0, &q(&[100.0])), &attr(23, 0, &c23)]);
    let sb = cat(&[
        &attr(1, 0, b"A"),
        &attr(2, 0, &seq(&[&blob(&d0), &blob(&d1)])),
        &attr(3, 0, &seq(&[&blob(&c0)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &seq(&[&cat(&[&u(1), &u(0)])])),
        &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
    ]);
    let mut st = CheckState::default();
    let story = decode_story(&sb, 0, &mut st).unwrap();
    assert!(!st.is_settled(), "valid C23 must decode as Use, not settle: {st:?}");
    assert!(story.is_some());
}

#[test]
fn r10_wire_bound_exceeds_encoded_len_for_every_record_kind() {
    use crate::authored::vector::{AnchorKind, Cap, Join, LiveShape, OpaqueRecord, ShapeKind, Stroke, UnknownProperty, WidthKnot, WidthProfile, pack_with_limit, record_wire_bound};
    use crate::color::RgbSpace;
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 { let mut x = self.0; x ^= x << 13; x ^= x >> 7; x ^= x << 17; self.0 = x; x }
        fn pick(&mut self, n: usize) -> usize { (self.next() as usize) % n }
        fn f(&mut self) -> f64 { ((self.next() % 2000) as f64 - 1000.) * 0.25 }
    }
    let mut rng = Rng(0x5eed_cafe_1234_9876);
    let make_geo = |rng: &mut Rng, closed_opt: Option<bool>| {
        let sc = 1 + rng.pick(3);
        let mut subs = Vec::with_capacity(sc);
        for _ in 0..sc {
            let ac = 2 + rng.pick(4);
            let mut anchors = Vec::with_capacity(ac);
            for _ in 0..ac {
                let p = [rng.f(), rng.f()];
                let a = match rng.pick(4) {
                    0 => Anchor::corner(p),
                    1 => { let o = [rng.f(), rng.f()]; Anchor::new(p, [-o[0], -o[1]], o, AnchorKind::SYMMETRIC) }
                    2 => Anchor::new(p, [rng.f(), rng.f()], [rng.f(), rng.f()], AnchorKind::SMOOTH),
                    _ => Anchor::new(p, [0., 0.], [rng.f(), rng.f()], AnchorKind(5)),
                };
                anchors.push(a);
            }
            subs.push(Subpath::new(&anchors, closed_opt.unwrap_or_else(|| rng.pick(2) == 0)));
        }
        Arc::new(PathGeometry::new(subs).unwrap())
    };
    let make_unknown = |rng: &mut Rng| -> crate::authored::vector::Unknown {
        if rng.pick(2) == 0 { return None; }
        let n = 1 + rng.pick(3);
        let mut props = Vec::with_capacity(n);
        for k in 0..n {
            let len = if rng.pick(8) == 0 { 2048 } else { rng.pick(12) };
            props.push(UnknownProperty { tag: vector_records::tag_word(90 + k as u64, crate::authored::vector::IGNORABLE | crate::authored::vector::COPY_SAFE, vector_records::ValueClass::Data), value: vec![k as u8; len].into() });
        }
        Some(props.into())
    };
    let make_color = |rng: &mut Rng| RgbColor {
        space: [RgbSpace::Srgb, RgbSpace::DisplayP3, RgbSpace::AdobeRgb, RgbSpace::ProPhoto][rng.pick(4)],
        rgba: [0.2, 0.4, 0.6, 0.8],
        linear_rgb: (rng.pick(2) == 0).then_some([0.1, 0.2, 0.3]),
    };
    let make_paint = |rng: &mut Rng| match rng.pick(4) {
        0 => Paint::Color { color: make_color(rng), unknown: make_unknown(rng) },
        1 => Paint::Gradient {
            gradient: Arc::new(Gradient {
                kind: GradientKind::Linear { start: [0., 0.], end: [10., 20.] },
                box_mode: GradientBox::Item, spread: GradientSpread::Pad, mix: GradientMix::Srgb,
                transform: Affine64::default(),
                stops: Box::new([(0., make_color(rng)), (1., make_color(rng))]),
            }),
            unknown: make_unknown(rng),
        },
        2 => Paint::Gradient {
            gradient: Arc::new(Gradient {
                kind: GradientKind::Radial { center0: [0., 0.], radius0: 1., center1: [5., 5.], radius1: 20. },
                box_mode: GradientBox::Item, spread: GradientSpread::Reflect, mix: GradientMix::Linear,
                transform: Affine64([1., 0., 0., 1., 2., 3.]),
                stops: Box::new([(0., make_color(rng)), (0.5, make_color(rng)), (1., make_color(rng))]),
            }),
            unknown: make_unknown(rng),
        },
        _ => Paint::Opaque(OpaqueRecord { kind: (91 << 4) | 1, id: 0, properties: attr(91, 5, &[1, 2, 3]).into() }),
    };
    let make_entry = |rng: &mut Rng| match rng.pick(3) {
        0 => PaintEntry::Fill(Fill { paint: make_paint(rng), unknown: make_unknown(rng) }),
        1 => {
            let profile = (rng.pick(2) == 0).then(|| Arc::new(WidthProfile::new(vec![
                WidthKnot::new(0, 0.0, 1.0, 1.0),
                WidthKnot::new(0, 0.5, 0.5, 1.5),
                WidthKnot::new(1, 1.0, 0.8, 0.8),
            ]).unwrap()));
            PaintEntry::Stroke(Stroke {
                paint: make_paint(rng),
                width: if rng.pick(2) == 0 { Stroke::DEFAULT_WIDTH } else { 1.0 + (rng.pick(40) as f64) * 0.25 },
                cap: [Cap::Butt, Cap::Round, Cap::Square][rng.pick(3)],
                join: [Join::Miter, Join::Round, Join::Bevel][rng.pick(3)],
                miter_limit: if rng.pick(2) == 0 { Stroke::DEFAULT_MITER_LIMIT } else { 8.0 },
                profile,
                ink_profile: None,
                unknown: make_unknown(rng),
            })
        }
        _ => PaintEntry::Opaque(OpaqueRecord { kind: (92 << 4) | 1, id: 0, properties: attr(92, 5, &[9]).into() }),
    };
    let make_steps = |rng: &mut Rng| {
        let mut entries = vec![
            StepEntry::Paint(make_entry(rng)),
            StepEntry::Contents { unknown: make_unknown(rng) },
            StepEntry::Map {
                op: Arc::new(match rng.pick(4) {
                    0 => StepOp::Affine(Affine64([1., 0., 0., 1., 4., -2.])),
                    1 => StepOp::Bend { style: 1, vertical: rng.pick(2) == 0, bend: 0.2, hd: 0.1, vd: -0.1, rect: [0., 0., 10., 10.] },
                    2 => StepOp::Perspective { rect: [0., 0., 10., 10.], corners: [[0., 0.], [10., 0.], [10., 10.], [0., 10.]] },
                    _ => {
                        let grid_n = if rng.pick(4) == 0 { 16 } else { 2 };
                        let u: Box<[f64]> = (0..grid_n).map(|k| k as f64 / (grid_n - 1) as f64).collect();
                        let v = u.clone();
                        let side = (grid_n - 1) * 3 + 1;
                        StepOp::Grid { rect: [0., 0., 10., 10.], u, v, controls: vec![[0., 0.]; side * side].into_boxed_slice() }
                    }
                }),
                unknown: make_unknown(rng),
            },
        ];
        if rng.pick(2) == 0 { entries.push(StepEntry::Paint(make_entry(rng))); }
        Arc::new(StepList::new(entries))
    };

    let long_name: Arc<str> = Arc::from("L".repeat(2048));
    let big_frame: Arc<[u8]> = cat(&[&spec_f(), &attr(31, 0, &vec![3u8; 4096])]).into();
    let mut all_records = Vec::new();
    for i in 1..=200u64 {
        let rec = match i % 5 {
            0 => {
                let mut p = PathItem::new(ItemId(i * 13), make_geo(&mut rng, None), Arc::new(Style::new((0..rng.pick(4)).map(|_| make_entry(&mut rng)).collect())));
                p.fill_rule = if rng.pick(2) == 0 { FillRule::NonZero } else { FillRule::EvenOdd };
                p.hidden = rng.pick(2) == 0;
                p.locked = rng.pick(2) == 0;
                p.name = [None, Some(Arc::from("")), Some(Arc::from("PathName")), Some(long_name.clone())][rng.pick(4)].clone();
                p.clip = (rng.pick(2) == 0).then(|| Arc::new(((*make_geo(&mut rng, Some(true))).clone(), if rng.pick(2) == 0 { FillRule::NonZero } else { FillRule::EvenOdd })));
                p.unknown = make_unknown(&mut rng);
                match rng.pick(6) {
                    0 => p.shape = Some(Arc::new(LiveShape { center: [5., 5.], size: [10., 8.], rotation: 0.2, kind: ShapeKind::Rectangle { radii: [1., 2., 3., 4.] } })),
                    1 => p.shape = Some(Arc::new(LiveShape { center: [5., 5.], size: [10., 8.], rotation: 0.2, kind: ShapeKind::Ellipse })),
                    2 => p.shape = Some(Arc::new(LiveShape { center: [5., 5.], size: [10., 8.], rotation: 0.2, kind: ShapeKind::Polygon { corners: 6 } })),
                    3 => p.shape = Some(Arc::new(LiveShape { center: [5., 5.], size: [10., 8.], rotation: 0.2, kind: ShapeKind::Star { points: 5, inner: 0.5 } })),
                    4 => {
                        let bkind = match rng.pick(6) {
                            0 => BalloonBodyKind::Ellipse,
                            1 => BalloonBodyKind::RoundedRect([1., 2., 3., 4.]),
                            2 => BalloonBodyKind::Burst { reps: 12, depth: 0.2, phase: 0.1 },
                            3 => BalloonBodyKind::Cloud { reps: 8, depth: 0.15, phase: 0.3 },
                            4 => BalloonBodyKind::Wavy { reps: 6, depth: 0.1, phase: 0.0 },
                            _ => BalloonBodyKind::Drawn { geometry: make_geo(&mut rng, Some(true)), rule: FillRule::EvenOdd },
                        };
                        let tkind = match rng.pick(4) {
                            0 => BalloonTailKind::Pointed,
                            1 => BalloonTailKind::Round,
                            2 => BalloonTailKind::Bubbles { count: 3, last_fraction: 0.25 },
                            _ => BalloonTailKind::Link { other_body: 2, other_attach: 0.5, other_width: 6.0 },
                        };
                        p.balloon = Some(Arc::new(BalloonRecipe {
                            next_key: 10,
                            bodies: Box::new([BalloonBody { key: 1, frame: [0., 0., 20., 10.], rotation: 0.1, pin: [10., 5.], scale: 1.0, kind: bkind }]),
                            tails: Box::new([BalloonTail { key: 3, body_key: 1, attach: 0.4, centerline: make_geo(&mut rng, Some(false)), base_width: 5.0, kind: tkind }]),
                        }));
                    }
                    _ => {}
                }
                Record::Path(p)
            }
            1 => {
                let mut t = TextItem::new(ItemId(i * 17), rng.pick(200), rng.pick(200), if rng.pick(4) == 0 { big_frame.clone() } else { spec_f().into() });
                t.hidden = rng.pick(2) == 0;
                t.locked = rng.pick(2) == 0;
                t.name = [None, Some(Arc::from("Title")), Some(long_name.clone())][rng.pick(3)].clone();
                t.steps = (rng.pick(2) == 0).then(|| make_steps(&mut rng));
                t.placement = if rng.pick(2) == 0 { Affine64::default() } else { Affine64([1., 0., 0., 1., 3., -4.]) };
                t.media = (0..rng.pick(4)).map(|k| k * 30).collect();
                t.links = (0..rng.pick(4)).map(|k| ItemId(k as u64 * 128 + 1)).collect();
                t.unknown = make_unknown(&mut rng);
                Record::Text(Box::new(t))
            }
            2 => {
                let mut g = GroupItem::new(ItemId(i * 19));
                g.hidden = rng.pick(2) == 0;
                g.locked = rng.pick(2) == 0;
                g.name = [None, Some(Arc::from("Grp")), Some(long_name.clone())][rng.pick(3)].clone();
                g.steps = (rng.pick(2) == 0).then(|| make_steps(&mut rng));
                g.placement = if rng.pick(2) == 0 { Affine64::default() } else { Affine64([2., 0., 0., 2., 1., 1.]) };
                g.clip = (rng.pick(2) == 0).then(|| Arc::new(((*make_geo(&mut rng, Some(true))).clone(), FillRule::NonZero)));
                g.opacity = [1.0, 0.5, 0.0, -0.0][rng.pick(4)];
                g.unknown = make_unknown(&mut rng);
                Record::Group(g)
            }
            3 => Record::Opaque(OpaqueRecord { kind: (95 << 4) | 1, id: i * 23, properties: vec![5u8; if rng.pick(4) == 0 { 4096 } else { 12 }].into() }),
            _ => Record::End,
        };
        let encoded = vector_records::encode_chunk(&VectorChunk::new(vec![rec.clone()]));
        assert!(record_wire_bound(&rec) >= encoded.len(), "record_wire_bound {} < encoded {} on case {i}: {rec:?}", record_wire_bound(&rec), encoded.len());
        all_records.push(rec);
    }
    let chunks = pack_with_limit(all_records, 1024);
    assert!(chunks.len() > 4);
    for ch in &chunks {
        let encoded = vector_records::encode_chunk(ch);
        assert_eq!(ch.wire_len(), encoded.len());
        assert!(ch.wire_bound() >= encoded.len());
        if ch.records().len() > 1 { assert!(ch.wire_len() <= 1024); }
    }
}

#[test]
fn r10_c23_stand_in_worked_bytes_and_outcomes() {
    let expected_worked = unhex(
        "20 01 00 40 08 00 00 00 00 00 00 59 40 e0 05 29 \
         01 ec 51 b8 1e 85 eb f1 3f 00 00 00 00 00 00 f0 3f \
         01 77 67 68 74 00 00 fa 43 01 6b 65 72 6e 01 00 \
         01 05 65 6e 2d 75 73 00",
    );
    assert_eq!(expected_worked.len(), 57);
    let mut style = CharStyle::new(0);
    style.size = Some(100.0);
    style.stand_in = Some(Box::new(StandIn {
        face: 1,
        size_ratio: 1.12,
        width_ratio: 1.0,
        axes: Box::new([(Tag4(*b"wght"), 500.0)]),
        features: Box::new([(Tag4(*b"kern"), 1)]),
        synthesis: 0,
        language: Some(Arc::from("en-us")),
        case: None,
    }));
    assert_eq!(super::text_story::encode_char_style(&style), expected_worked);

    let mut remapped = style.clone();
    remapped.remap_faces(|i| i + 10);
    assert_eq!(remapped.face, 10);
    assert_eq!(remapped.stand_in.as_ref().unwrap().face, 11);

    let d0 = attr(1, 0, &seq(&[&blob(b"Lato")]));
    let d1 = attr(1, 0, &seq(&[&blob(b"Carlito")]));
    let wrap_c = |c_bytes: &[u8]| cat(&[
        &attr(1, 0, b"A"),
        &attr(2, 0, &seq(&[&blob(&d0), &blob(&d1)])),
        &attr(3, 0, &seq(&[&blob(c_bytes)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &seq(&[&cat(&[&u(1), &u(0)])])),
        &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
    ]);

    let mut st = CheckState::default();
    let decoded = decode_story(&wrap_c(&expected_worked), 0, &mut st).unwrap().unwrap();
    assert!(!st.is_settled());
    assert_eq!(decoded.chars[0], style);
    assert_eq!(super::text_story::encode_char_style(&decoded.chars[0]), expected_worked);

    let ok_cases: &[(&str, Vec<u8>)] = &[
        ("row13_absent", attr(1, 0, &u(0))),
        ("row13_explicit_defaults", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row13_unsorted_tags", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[
            &u(1), &q(&[1.0, 1.0]),
            &seq(&[&cat(&[b"wdth", &h(100.0)]), &cat(&[b"wght", &h(400.0)])]),
            &seq(&[&cat(&[b"liga", &u(1)]), &cat(&[b"kern", &u(0)])]),
            &[3, 1], &blob(b"ja"), &[1, 4],
        ]))])),
        ("row05_neg_zero_axis", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[
            &u(1), &q(&[1.0, 1.0]),
            &seq(&[&cat(&[b"wght", &h(-0.0)])]),
            &[0, 0, 0, 0],
        ]))])),
    ];
    for (name, c_bytes) in ok_cases {
        let mut st = CheckState::default();
        let story = decode_story(&wrap_c(c_bytes), 0, &mut st).unwrap().unwrap_or_else(|| panic!("{name} failed to decode"));
        assert!(!st.is_settled(), "{name} unexpectedly settled: {st:?}");
        if *name == "row05_neg_zero_axis" {
            let v = story.chars[0].stand_in.as_ref().unwrap().axes[0].1;
            assert_eq!(v.to_bits(), 0.0f32.to_bits(), "row 05 must canonicalize -0.0 to +0.0");
        }
    }

    let settle_cases: &[(&str, Vec<u8>)] = &[
        ("row02_truncated", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &[1, 0, 0])])),
        ("row02_nonfinite_size", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[f64::NAN, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row02_nonfinite_width", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, f64::INFINITY]), &[0, 0, 0, 0, 0]]))])),
        ("row02_nonfinite_axis", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &seq(&[&cat(&[b"wght", &h(f32::NAN)])]), &[0, 0, 0, 0]]))])),
        ("row02_bad_opt_bool", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 2, 0]]))])),
        ("row02_bad_utf8_lang", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 1], &blob(&[0xff]), &[0]]))])),
        ("row03_trailing_byte", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 0, 0, 0]]))])),
        ("row04_nonzero_flags", cat(&[&attr(1, 0, &u(0)), &attr(23, 1, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row05_35_neg_zero_size", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[-0.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row08_unknown_synth_bit", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 4, 0, 0]]))])),
        ("row08_unknown_case", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 0, 1, 5]]))])),
        ("row30_face_oob", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(2), &q(&[1.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row32_dup_axis", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &seq(&[&cat(&[b"wght", &h(400.0)]), &cat(&[b"wght", &h(700.0)])]), &[0, 0, 0, 0]]))])),
        ("row32_dup_feature", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0], &seq(&[&cat(&[b"kern", &u(1)]), &cat(&[b"kern", &u(0)])]), &[0, 0, 0]]))])),
        ("row34_bad_tag4", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &seq(&[&cat(&[&[1, b'g', b'h', b't'], &h(400.0)])]), &[0, 0, 0, 0]]))])),
        ("row34_feat_over_u32", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0], &seq(&[&cat(&[b"kern", &u(u64::from(u32::MAX) + 1)])]), &[0, 0, 0]]))])),
        ("row35_zero_size", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[0.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row35_neg_size", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[-1.0, 1.0]), &[0, 0, 0, 0, 0]]))])),
        ("row35_zero_width", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 0.0]), &[0, 0, 0, 0, 0]]))])),
        ("row35_bad_lang_syntax", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 1], &blob(b"en_US"), &[0]]))])),
        ("row35_empty_lang", cat(&[&attr(1, 0, &u(0)), &attr(23, 0, &cat(&[&u(1), &q(&[1.0, 1.0]), &[0, 0, 0, 1], &blob(b""), &[0]]))])),
    ];
    for (name, c_bytes) in settle_cases {
        let mut st = CheckState::default();
        let _ = decode_story(&wrap_c(c_bytes), 0, &mut st);
        assert!(st.is_settled(), "{name} must settle");
    }

    let s_good = wrap_c(&expected_worked);
    let s_bad = wrap_c(&settle_cases[0].1);
    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![
            Record::Text(Box::new(TextItem::new(ItemId(1), 0, 2, spec_f().into()))),
            Record::Text(Box::new(TextItem::new(ItemId(2), 1, 2, spec_f().into()))),
        ]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(s_good)), Slot::TextStory(Resource::from(s_bad)), Slot::TextResult(Resource::from(spec_r()))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(save_editor(&r9_editor(vo))) else { panic!("object with good + bad C23 texts must open editable") };
    let rv = artwork.vectors.iter().next().unwrap().2;
    let t1 = rv.record(rv.find(ItemId(1)).unwrap()).unwrap().text().unwrap();
    let t2 = rv.record(rv.find(ItemId(2)).unwrap()).unwrap().text().unwrap();
    assert!(!t1.state().is_settled(), "valid C23 text must stay editable");
    assert!(t2.state().is_settled(), "faulty C23 text must settle only itself");
}

#[test]
fn r10_core_self_resolves_caches_parsed_and_paste_checks_history() {
    let s_res = Resource::from(spec_s());
    let r_res = Resource::from(spec_r());
    assert!(s_res.parsed::<super::text_frame::CachedStory>().is_none());
    assert!(r_res.parsed::<super::text_frame::CachedResult>().is_none());

    let vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s_res.clone()), Slot::TextResult(r_res.clone())]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let ed = r9_editor(vo.clone());
    assert!(s_res.parsed::<super::text_frame::CachedStory>().is_some());
    assert!(r_res.parsed::<super::text_frame::CachedResult>().is_some());
    let resolved = r9_first_vo(&ed);
    let ed2 = r9_editor(vo);
    let resolved2 = r9_first_vo(&ed2);
    match (
        resolved.record(resolved.find(ItemId(1)).unwrap()).unwrap().text().unwrap().state(),
        resolved2.record(resolved2.find(ItemId(1)).unwrap()).unwrap().text().unwrap().state(),
    ) {
        (
            TextState::Editable { story: s1, result: Some(r1), .. },
            TextState::Editable { story: s2, result: Some(r2), .. },
        ) => {
            assert!(Arc::ptr_eq(s1, s2), "reader parsed cache must reuse validated Story Arc");
            assert!(Arc::ptr_eq(r1, r2), "reader parsed cache must reuse validated TextResult Arc");
        }
        other => panic!("expected Editable with cached Arcs, got {other:?}"),
    }

    let broken_r = Resource::from(vec![0xffu8; 4]);
    let bad_vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s_res), Slot::TextResult(broken_r)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let mut bad_art = ed.document().artwork.clone();
    let vh = bad_art.vectors.iter().next().unwrap().0;
    *bad_art.vectors.get_mut(vh).unwrap() = bad_vo;
    assert!(crate::Document::from_artwork(bad_art).is_err(), "Document::from_artwork must reject broken R");

    let shared_id = PortableId::random();
    let s1 = Resource::with_id(shared_id, Arc::from(spec_s()));
    let mut s2_bytes = spec_s();
    s2_bytes[2] = b'Q';
    let s2 = Resource::with_id(shared_id, Arc::from(s2_bytes));
    let make_vo = |s: Resource<[u8]>| VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s), Slot::TextResult(Resource::from(spec_r()))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let mut dst_ed = r9_editor(make_vo(s1));
    let first_occ = dst_ed.document().scene().order().iter().copied().find(|&h| dst_ed.document().scene().vector_layer(h).is_some()).unwrap();
    let del_edit = dst_ed.document().delete_layers_edit(&[first_occ]).unwrap();
    dst_ed.perform(del_edit).unwrap();
    assert_eq!(dst_ed.document().artwork.vectors.iter().count(), 0);

    let mut src_doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let (src_occ, src_edit) = src_doc.create_vector_layer_edit("Incoming", make_vo(s2), None, 0).unwrap();
    src_doc.apply(src_edit).unwrap();
    let (paste_edit, _) = dst_ed.import_layers_edit(&src_doc.snapshot(), &[src_occ], None, 0, [0, 0]).expect("Editor::import_layers_edit must remap against undo history");
    dst_ed.perform(paste_edit).unwrap();
    let pasted_id = dst_ed.document().artwork.vectors.iter().next().unwrap().2.slots().iter().find_map(|s| match s { Slot::TextStory(b) => Some(b.id()), _ => None }).unwrap();
    assert_ne!(pasted_id, shared_id, "history conflict must remap incoming ID");
    assert!(matches!(open_outcome(save_editor(&dst_ed)), super::codec::OpenOutcome::Candidate { .. }));
    assert!(dst_ed.undo().unwrap());
    assert!(dst_ed.undo().unwrap());
    assert_eq!(dst_ed.document().artwork.vectors.iter().count(), 1);
}

#[test]
fn r13_fplum_fbuck_paste_crc32_collision_live_undo_redo() {
    let base = save_editor(&worked_text_editor());
    let sid = PortableId::random();
    let make = |text: &[u8], locked: bool| rewrite_package(&base, |m, p| {
        let st = with_fields(&spec_s(), &[(1, 0, Some(text)), (5, 0, Some(&[1, 9, 0]))]);
        assert_eq!(st.len(), 44);
        assert_eq!(crc32fast::hash(&st), 0x039c_0dc0);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        let old = vo["data"]["slots"][0]["ref"].clone();
        append_pack_resource(m, p, "capy.text-story/1", "raw", json!({}), &st);
        m["resources"].as_array_mut().unwrap().last_mut().unwrap()["id"] = json!(sid);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][0] = json!({"ref": sid});
        m["resources"].as_array_mut().unwrap().retain(|r| r["id"] != old);
        if locked {
            let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &with_fields(&spec_r(), &[(8, 0, Some(&[1, 3, 0]))]));
            let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["slots"][1] = json!({"ref": rid});
        }
    });
    let story_texts = |pkg: &[u8]| -> Vec<String> {
        let mut out = Vec::new();
        rewrite_package(pkg, |m, p| {
            for r in m["resources"].as_array().unwrap() {
                if r["type"] == "capy.text-story/1" {
                    let off = r["location"]["offset"].as_str().unwrap().parse::<usize>().unwrap();
                    let len = r["bytes"].as_str().unwrap().parse::<usize>().unwrap();
                    out.push(String::from_utf8_lossy(&p[off + 2..off + 11]).into_owned());
                    assert_eq!(len, 44);
                }
            }
        });
        out.sort();
        out
    };
    let open_ed = |pkg: Vec<u8>| -> crate::Editor {
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("expected Candidate") };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let pick_layer = |ed: &crate::Editor| {
        ed.document().scene().order().iter().copied().find(|&h| {
            matches!(ed.document().scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Vector(_) | crate::OccurrenceContent::Objects(_))
        }).unwrap()
    };

    for (dst_locked, src_locked) in [(false, false), (true, true), (false, true), (true, false)] {
        let mut dst = open_ed(make(b"Aplumless", dst_locked));
        let src = open_ed(make(b"Abuckeroo", src_locked));
        let (edit, _) = dst.import_layers_edit(&src.document().snapshot(), &[pick_layer(&src)], None, 0, [7, -3]).unwrap();
        dst.perform(edit).unwrap();
        let saved = save_editor(&dst);
        assert_eq!(story_texts(&saved), vec!["Abuckeroo", "Aplumless"], "case ({dst_locked},{src_locked}) must preserve both colliding stories");
        let reopened = open_ed(saved);
        assert_eq!(reopened.document().artwork.vectors.iter().count() + reopened.document().artwork.objects.iter().count(), 2);
        assert!(dst.undo().unwrap());
        assert_eq!(story_texts(&save_editor(&dst)), vec!["Aplumless"]);
        assert!(dst.redo().unwrap());
        assert_eq!(story_texts(&save_editor(&dst)), vec!["Abuckeroo", "Aplumless"]);
    }

    let fplum = make(b"Aplumless", true);
    let fbuck = make(b"Abuckeroo", true);
    for mode in ["undo", "redo"] {
        let mut dst = crate::Editor::new(crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() }));
        let plum_ed = open_ed(fplum.clone());
        let buck_ed = open_ed(fbuck.clone());
        let (e1, _) = dst.import_layers_edit(&plum_ed.document().snapshot(), &[pick_layer(&plum_ed)], None, 0, [0, 0]).unwrap();
        dst.perform(e1).unwrap();
        if mode == "undo" {
            let remove_edit = dst.next_history_edit(false).unwrap().clone();
            dst.perform(remove_edit).unwrap();
        } else {
            assert!(dst.undo().unwrap());
        }
        let (e2, _) = dst.import_layers_edit(&buck_ed.document().snapshot(), &[pick_layer(&buck_ed)], None, 0, [0, 0]).unwrap();
        dst.perform(e2).unwrap();
        assert_eq!(story_texts(&save_editor(&dst)), vec!["Abuckeroo"], "history-{mode} must not overwrite incoming story with historical CRC32 twin");
        assert!(dst.undo().unwrap());
        if mode == "undo" {
            assert!(dst.undo().unwrap());
            assert_eq!(story_texts(&save_editor(&dst)), vec!["Aplumless"]);
        }
    }

    struct DiskLike { bytes: Arc<[u8]>, reads: std::sync::atomic::AtomicUsize }
    impl super::ByteSource for DiskLike {
        fn byte_len(&self) -> u64 { self.bytes.len() as u64 }
        fn poll(&self, offset: u64, len: usize) -> Result<super::RangeState, String> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.bytes.poll(offset, len)
        }
    }
    let cancel = AtomicBool::new(false);
    let s1 = Arc::new(DiskLike { bytes: Arc::from(fplum.clone()), reads: Default::default() });
    let s2 = Arc::new(DiskLike { bytes: Arc::from(fplum.clone()), reads: Default::default() });
    let open_disk = |s: Arc<DiskLike>| {
        let backing = super::ImmutableBacking::new(s).unwrap();
        let super::codec::OpenOutcome::Candidate { artwork, .. } = super::codec::open(backing, crate::ProjectLimits::default(), &cancel).unwrap() else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let mut d1 = open_disk(s1.clone());
    let d2 = open_disk(s2.clone());
    s1.reads.store(0, std::sync::atomic::Ordering::Relaxed);
    s2.reads.store(0, std::sync::atomic::Ordering::Relaxed);
    let (e_diff, _) = d1.import_layers_edit(&d2.document().snapshot(), &[pick_layer(&d2)], None, 0, [0, 0]).unwrap();
    assert_eq!((s1.reads.load(std::sync::atomic::Ordering::Relaxed), s2.reads.load(std::sync::atomic::Ordering::Relaxed)), (0, 0), "paste must never read disk backings");
    d1.perform(e_diff).unwrap();
    let slot_ids: BTreeSet<PortableId> = d1.document().artwork.objects.iter().filter_map(|(_, _, o)| o.vector.as_ref()).flat_map(|pv| pv.1.iter()).filter_map(|sl| match sl { Slot::Resource(r) if r.kind.as_ref() == "capy.text-story/1" => Some(r.id), _ => None }).collect();
    assert_eq!(slot_ids.len(), 2, "unproved disk-backed preserved resources from different files must get a fresh ID on paste");

    let (e_same, _) = d1.import_layers_edit(&d1.document().snapshot(), &[pick_layer(&d1)], None, 0, [0, 0]).unwrap();
    d1.perform(e_same).unwrap();
    let slot_ids_same: BTreeSet<PortableId> = d1.document().artwork.objects.iter().filter_map(|(_, _, o)| o.vector.as_ref()).flat_map(|pv| pv.1.iter()).filter_map(|sl| match sl { Slot::Resource(r) if r.kind.as_ref() == "capy.text-story/1" => Some(r.id), _ => None }).collect();
    assert_eq!(slot_ids_same.len(), 2, "pasting from the same stored range of the same backing keeps its ID");
}

#[test]
fn r13_budget9_oversized_opaque_story_counts_zero() {
    let base_s = spec_s();
    let each_r_len = ((512usize << 20) - base_s.len()) / 8;
    let pad_len = each_r_len - spec_r().len() - 6;
    let mut big_r = spec_r();
    big_r.extend(attr(31, 1, &vec![0u8; pad_len]));
    let diff = each_r_len - big_r.len();
    let mut big_r_last = spec_r();
    big_r_last.extend(attr(31, 1, &vec![0u8; pad_len + diff + ((512usize << 20) - base_s.len() - each_r_len * 8)]));
    let r_z = r9_deflate(big_r);
    let mut slots: Vec<Slot> = vec![Slot::TextStory(r9_deflate(base_s))];
    let mut records = Vec::new();
    for i in 0..8usize {
        let res = if i < 7 { r_z.alias(PortableId::random()) } else { r9_deflate(big_r_last.clone()) };
        slots.push(Slot::TextResult(res));
        records.push(Record::Text(Box::new(TextItem::new(ItemId(i as u64 + 1), 0, i + 1, spec_f().into()))));
    }
    let full_vo = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), slots.into())
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let bound_pkg = save_editor(&r9_editor(full_vo));
    let budget9_pkg = rewrite_package(&bound_pkg, |m, p| {
        let mut st = spec_s();
        let pad = (16usize << 20) - st.len() - 6 + 1;
        st.extend(attr(31, 0, &vec![0u8; pad]));
        assert_eq!(st.len(), (16 << 20) + 1);
        let sid = append_pack_resource(m, p, "capy.text-story/1", "raw", json!({}), &st);
        let t9 = rec(5, &cat(&[&attr(15, 8, &u(9)), &attr(16, 8, &u(1)), &attr(18, 0, &spec_f())]), 9, 0);
        let cid = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &t9);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["items"].as_array_mut().unwrap().push(json!({"ref": cid}));
        vo["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": sid}));
        vo["data"]["next_item"] = json!("10");
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(budget9_pkg) else { panic!("budget9 must open editable") };
    let v = artwork.vectors.iter().next().unwrap().2;
    let editable_n = v.records().filter(|(_, r)| r.text().is_some_and(|t| !t.state().is_settled())).count();
    let settled_n = v.records().filter(|(_, r)| r.text().is_some_and(|t| t.state().is_settled())).count();
    assert_eq!((editable_n, settled_n), (8, 1));
    let ed = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let super::codec::OpenOutcome::Candidate { artwork: again, .. } = open_outcome(save_editor(&ed)) else { panic!("budget9 resave must reopen editable") };
    let v2 = again.vectors.iter().next().unwrap().2;
    assert_eq!(v2.records().filter(|(_, r)| r.text().is_some_and(|t| !t.state().is_settled())).count(), 8);
    assert_eq!(v2.records().filter(|(_, r)| r.text().is_some_and(|t| t.state().is_settled())).count(), 1);

    let inflated_stored_pkg = rewrite_package(&bound_pkg, |m, p| {
        let raw_s = spec_s();
        let mut deflated = Vec::new();
        for _ in 0..10 { deflated.extend_from_slice(&[0x00, 0x00, 0x00, 0xff, 0xff]); }
        let len = raw_s.len() as u16;
        deflated.push(0x01);
        deflated.extend_from_slice(&len.to_le_bytes());
        deflated.extend_from_slice(&(!len).to_le_bytes());
        deflated.extend_from_slice(&raw_s);
        assert!(deflated.len() as u64 > max_compressed_text_bytes(raw_s.len() as u64));
        let sid = append_pack_resource(m, p, "capy.text-story/1", "capy.deflate-bytes/1", json!({"decoded_bytes": raw_s.len().to_string()}), &deflated);
        let t9 = rec(5, &cat(&[&attr(15, 8, &u(9)), &attr(16, 8, &u(1)), &attr(18, 0, &spec_f())]), 9, 0);
        let cid = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &t9);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["items"].as_array_mut().unwrap().push(json!({"ref": cid}));
        vo["data"]["slots"].as_array_mut().unwrap().push(json!({"ref": sid}));
        vo["data"]["next_item"] = json!("10");
    });
    let super::codec::OpenOutcome::Candidate { artwork: art_over_stored, .. } = open_outcome(inflated_stored_pkg) else {
        panic!("compressed S over stored limit alongside 512 MiB must count zero and settle under 06");
    };
    let vs = art_over_stored.vectors.iter().next().unwrap().2;
    assert_eq!(vs.records().filter(|(_, r)| r.text().is_some_and(|t| !t.state().is_settled())).count(), 8);
    assert_eq!(vs.records().filter(|(_, r)| r.text().is_some_and(|t| t.state().is_settled())).count(), 1);
    assert!(matches!(vs.slots()[9], Slot::Resource(_)));
}

#[test]
fn r13_cache0_cache1_invalid_story_and_result_cannot_bypass_validation() {
    let mut st = CheckState::default();
    let mut story = decode_story(&spec_s(), 0, &mut st).unwrap().unwrap();
    let frame = decode_frame(&spec_f(), 0, &mut st).unwrap().unwrap();
    let mut result = (*decode_result(&spec_r(), &[], &[], Some(&story), Some(&frame), &mut st).unwrap().full.unwrap()).clone();
    story.chars[0].stand_in = Some(Box::new(StandIn {
        face: 1, size_ratio: 1.1, width_ratio: 1.0,
        axes: Box::default(), features: Box::default(), synthesis: 0, language: None, case: None,
    }));
    let bad_s = Resource::from(super::text_story::encode_story(&story));
    let good_r = Resource::from(spec_r());
    let vo0 = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(bad_s), Slot::TextResult(good_r)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let mut e0 = worked_text_editor();
    assert!(r9_apply(&mut e0, vo0).is_err(), "cache0 invalid C23.face=1 must not stay editable over editable text");

    result.playback.silhouette = Box::new([CoverageRef::Instance(1)]);
    let good_s = Resource::from(spec_s());
    let bad_r = Resource::from(encode_result(&result));
    let vo1 = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(1), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(good_s), Slot::TextResult(bad_r)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let mut e1 = worked_text_editor();
    assert!(r9_apply(&mut e1, vo1).is_err(), "cache1 invalid R9=Instance(1) must be refused");
}

#[test]
fn r13_v3_2x_refuses_changed_property_over_16_mib() {
    let col = rec(4, &attr(13, 0, &[0u8; 18]), 0, 0);
    let ink = |n: usize| rec(3, &cat(&[&attr(7, 12, &col), &attr(31, 3, &vec![0u8; n])]), 0, 0);
    let n = 16usize << 20;
    let v3 = ink(n - (ink(n).len() - n));
    assert_eq!(v3.len(), n);
    let path_rec = rec(1, &cat(&[&attr(1, 0, &vector_records::encode_geometry(&rect_geo(0., 0., 8., 8.))), &attr(3, 12, &v3)]), 2, 0);
    let raw = rewrite_package(&save_editor(&worked_text_editor()), |m, p| {
        let cid = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &path_rec);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["items"].as_array_mut().unwrap().push(json!({"ref": cid}));
        vo["data"]["next_item"] = json!("3");
    });
    let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(raw) else { panic!("v3-pre must open editable") };
    let mut e = crate::Editor::new(crate::Document::from_artwork(artwork).unwrap());
    let before = e.document().artwork.clone();
    let v = r9_first_vo(&e);
    let next = v.transform_paths(&[v.find(ItemId(2)).unwrap()], Affine64([2., 0., 0., 2., 0., 0.]), true).unwrap();
    assert!(vector_records::encode_style(&next.record(next.find(ItemId(2)).unwrap()).unwrap().path().unwrap().style).len() > vector_records::MAX_PROPERTY_BYTES);
    assert!(r9_apply(&mut e, next).is_err(), "v3-2x pushing V3 past 16 MiB must be refused");
    assert_eq!(e.document().artwork, before);
    assert!(matches!(open_outcome(save_editor(&e)), super::codec::OpenOutcome::Candidate { .. }));
}

#[test]
fn r13_linked_text_retarget_part_group_cut_and_far_move() {
    let make_linked = || {
        let balloon = BalloonRecipe {
            next_key: 3,
            bodies: Box::new([
                BalloonBody { key: 1, frame: [10., 20., 10., 10.], rotation: 0.0, pin: [15., 25.], scale: 1.0, kind: BalloonBodyKind::Ellipse },
                BalloonBody { key: 2, frame: [75., 20., 10., 10.], rotation: 0.0, pin: [80., 25.], scale: 1.0, kind: BalloonBodyKind::Ellipse },
            ]),
            tails: Box::default(),
        };
        let mut p2 = PathItem::new(ItemId(2), Arc::new(rect_geo(10., 20., 10., 10.)), Arc::new(Style::default()));
        p2.balloon = Some(Arc::new(balloon));
        let p3 = p2.transformed(Affine64([1., 0., 0., 1., 65., 0.]), true).unwrap();
        let mut p3 = p3;
        p3.id = ItemId(3);
        let frame = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: 1 }]), padding: Padding::Disk(0.) }]);
        let mut t = TextItem::new(ItemId(1), 0, 1, super::text_frame::encode_frame(&frame).into());
        t.links = Box::new([ItemId(2)]);
        let vo = VectorObject::with_slots(
            VectorObject::from_records(vec![Record::Text(Box::new(t)), Record::Path(p2), Record::Path(p3)]).chunks().to_vec(),
            Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(save_editor(&r9_editor(vo))) else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };

    let mut e = make_linked();
    let v = r9_first_vo(&e);
    let tpos = v.find(ItemId(1)).unwrap();
    let mut t = v.record(tpos).unwrap().text().unwrap().clone();
    t.links = Box::new([ItemId(3)]);
    assert!(r9_apply(&mut e, v.replace([(tpos, Some(Record::Text(Box::new(t))))])).is_err(), "move-retarget changing V22 to #3 must be refused");

    let mut e = make_linked();
    let v = r9_first_vo(&e);
    let tpos = v.find(ItemId(1)).unwrap();
    let mut t = v.record(tpos).unwrap().text().unwrap().clone();
    let f2 = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: 2 }]), padding: Padding::Disk(0.) }]);
    t.frame_bytes = super::text_frame::encode_frame(&f2).into();
    assert!(r9_apply(&mut e, v.replace([(tpos, Some(Record::Text(Box::new(t))))])).is_err(), "move-part changing F10 body key 1->2 must be refused");

    let mut e = make_linked();
    let v = r9_first_vo(&e);
    let ppos = v.find(ItemId(2)).unwrap();
    let p = v.record(ppos).unwrap().path().unwrap().clone();
    let mut g = GroupItem::new(ItemId(4));
    g.clip = Some(Arc::new((rect_geo(30., 30., 40., 40.), FillRule::NonZero)));
    let next = v.splice(BTreeMap::from([(ppos, vec![Record::Group(g), Record::Path(p), Record::End])]));
    assert!(r9_apply(&mut e, next).is_err(), "move-group-cut adding parent V25 clip must be refused");

    let mut e = make_linked();
    let v = r9_first_vo(&e);
    let ppos = v.find(ItemId(2)).unwrap();
    let tpos = v.find(ItemId(1)).unwrap();
    let p = v.record(ppos).unwrap().path().unwrap().clone();
    let t = v.record(tpos).unwrap().text().unwrap().clone();
    let m = Affine64([1., 0., 0., 1., 1_000_000., 1.]);
    let mp = p.transformed(m, true).unwrap();
    let mut mt = t.clone();
    mt.placement = m.compose(mt.placement);
    r9_apply(&mut e, v.replace([(ppos, Some(Record::Path(mp.clone()))), (tpos, Some(Record::Text(Box::new(mt.clone()))))]))
        .expect("moving everything together by 1,000,000 px must pass");

    let mut e = make_linked();
    let v = r9_first_vo(&e);
    for shift in [0.0001_f64, 1.0_f64, 9.0_f64] {
        let mut shifted_p = mp.clone();
        let b = &mut Arc::make_mut(shifted_p.balloon.as_mut().unwrap()).bodies[0];
        b.frame[0] += shift;
        b.pin[0] += shift;
        assert!(r9_apply(&mut e, v.replace([(ppos, Some(Record::Path(shifted_p))), (tpos, Some(Record::Text(Box::new(mt.clone()))))])).is_err(), "far-move shifting body by {shift} px at 1,000,000 px must be refused");
    }

    let e = make_linked();
    let v = r9_first_vo(&e);
    let ppos = v.find(ItemId(2)).unwrap();
    let tpos = v.find(ItemId(1)).unwrap();
    let p = v.record(ppos).unwrap().path().unwrap().clone();
    let t = v.record(tpos).unwrap().text().unwrap().clone();
    let mut bent_g = GroupItem::new(ItemId(5));
    bent_g.steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Contents { unknown: None },
        StepEntry::Map { op: Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.25, hd: 0., vd: 0., rect: [0., 0., 100., 100.] }), unknown: None },
    ])));
    bent_g.clip = Some(Arc::new((rect_geo(0., 0., 100., 100.), FillRule::NonZero)));
    let wrapped_vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Group(bent_g.clone()), Record::Text(Box::new(t.clone())), Record::Path(p.clone()), Record::End]).chunks().to_vec(),
        v.slots().clone(),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork: wrap_art, .. } = open_outcome(save_editor(&r9_editor(wrapped_vo))) else { panic!() };
    let mut eg = crate::Editor::new(crate::Document::from_artwork(wrap_art).unwrap());
    let vg = r9_first_vo(&eg);
    let gpos = vg.find(ItemId(5)).unwrap();
    let mut moved_g = vg.record(gpos).unwrap().group().unwrap().clone();
    moved_g.placement = Affine64([1., 0., 0., 1., 25., -10.]);
    r9_apply(&mut eg, vg.replace([(gpos, Some(Record::Group(moved_g)))])).expect("moving clipped+bent common ancestor via V17 must pass");
    let vg2 = r9_first_vo(&eg);
    let mut rebent_g = vg2.record(vg2.find(ItemId(5)).unwrap()).unwrap().group().unwrap().clone();
    rebent_g.steps = Some(Arc::new(StepList::new(vec![
        StepEntry::Contents { unknown: None },
        StepEntry::Map { op: Arc::new(StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: [0., 0., 100., 100.] }), unknown: None },
    ])));
    assert!(r9_apply(&mut eg, vg2.replace([(vg2.find(ItemId(5)).unwrap(), Some(Record::Group(rebent_g)))])).is_err(), "changing group step before a cut must be refused");

    let mut plain_t = TextItem::new(ItemId(1), 0, 1, super::text_frame::encode_frame(&Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: 0 }]), padding: Padding::Disk(0.) }])).into());
    plain_t.links = Box::new([ItemId(2)]);
    let plain_p = PathItem::new(ItemId(2), Arc::new(rect_geo(10., 20., 40., 30.)), Arc::new(Style::default()));
    let plain_vo = VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(plain_t)), Record::Path(plain_p)]).chunks().to_vec(),
        Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let super::codec::OpenOutcome::Candidate { artwork: plain_art, .. } = open_outcome(save_editor(&r9_editor(plain_vo))) else { panic!() };
    let mut ep = crate::Editor::new(crate::Document::from_artwork(plain_art).unwrap());
    let vp = r9_first_vo(&ep);
    let mut text_only_moved = vp.record(vp.find(ItemId(1)).unwrap()).unwrap().text().unwrap().clone();
    text_only_moved.placement = Affine64([1., 0., 0., 1., 0.001, 0.]);
    assert!(r9_apply(&mut ep, vp.replace([(vp.find(ItemId(1)).unwrap(), Some(Record::Text(Box::new(text_only_moved))))])).is_err(), "moving only Text by 0.001 px must be refused");
}

fn locked_text(undo: usize) -> CopyOffer { CopyOffer { undo: Steps { kept: undo, total: undo }, locked: true, ..Default::default() } }
fn recovered(store: &mut SessionStore, budget: &crate::MemoryBudget) -> (Option<CopyOffer>, super::session::OpenSession) {
    let cancel = AtomicBool::new(false);
    match pollster::block_on(store.load_with_budget(crate::ProjectLimits::default(), &cancel, budget.clone())) {
        Ok(session) => (None, session.unwrap()),
        Err(refusal) => (refusal.copy, pollster::block_on(store.copy(&refusal.copy.unwrap(), crate::ProjectLimits::default(), &cancel, budget.clone(), |_| Ok(()))).unwrap()),
    }
}

#[test]
fn r13_astra5_mem2_recovery_admits_current_before_history_promotion() {
    let make_vo = |s: Resource<[u8]>, r: Resource<[u8]>, id: u64| VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(id), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s), Slot::TextResult(r)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let open_ed = |pkg: Vec<u8>| {
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let mut e = open_ed(save_editor(&worked_text_editor()));
    let mut s64 = spec_s();
    s64.extend(attr(31, 0, &vec![0u8; 64 * 1024]));
    r9_apply(&mut e, make_vo(Resource::from(s64), Resource::from(spec_r()), 2)).unwrap();

    let mut big_s = spec_s();
    big_s.extend(attr(31, 0, &vec![0u8; 128 * 1024]));
    let locked_pkg = rewrite_package(&save_editor(&r9_editor(make_vo(r9_deflate(big_s), Resource::from(spec_r()), 1))), |m, p| {
        let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &[0u8]);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][1] = json!({"ref": rid});
    });
    let locked_src = open_ed(locked_pkg);
    let locked_occ = locked_src.document().scene().order().iter().copied().find(|&h| matches!(locked_src.document().scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Objects(_))).unwrap();
    let (paste_edit, _) = e.import_layers_edit(&locked_src.document().snapshot(), &[locked_occ], None, 0, [7, -3]).unwrap();
    e.perform(paste_edit).unwrap();
    assert!(e.undo().unwrap());

    let cancel = AtomicBool::new(false);
    let dir = std::env::temp_dir().join(format!("capy-r13-mem2-{}", PortableId::random()));
    let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
    let cap = e.capture_session(e.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store.checkpoint(&cap, json!({}).into(), &cancel)).unwrap();
    for k in [200u64, 265, 338, 377, 512] {
        let budget = crate::MemoryBudget::with_facts(crate::MemoryFacts { override_bytes: Some(1 << 30), ..Default::default() });
        let _drain = budget.admit_import(budget.import_headroom_bytes().saturating_sub(k * 1024)).unwrap();
        let (offer, recovered) = recovered(&mut store, &budget);
        assert!(offer.is_none_or(|offer| !offer.older && offer.blank == 0 && !offer.damaged), "k={k} KiB: {offer:?}");
        assert_eq!(recovered.editor.document().artwork, e.document().artwork, "k={k} KiB current artwork mismatch");
        assert!(matches!(open_outcome(save_editor(&recovered.editor)), super::codec::OpenOutcome::Candidate { .. }));
    }
    let _ = std::fs::remove_dir_all(&dir);

    let mut huge_s = spec_s();
    huge_s.extend(attr(31, 0, &vec![0u8; 256 * 1024]));
    let promotable_vo = make_vo(r9_deflate(huge_s), Resource::from(spec_r()), 1);
    let promotable_pkg = save_editor(&r9_editor(promotable_vo));
    let mut cur_locked_doc = open_ed(promotable_pkg.clone()).document().clone();
    let (vh, vid, _) = cur_locked_doc.artwork.vectors.iter().next().unwrap();
    let mut locked_ed = open_ed(rewrite_package(&promotable_pkg, |m, p| {
        let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &[0u8]);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][1] = json!({"ref": rid});
    }));
    let dir2 = std::env::temp_dir().join(format!("capy-r13-curlock-{}", PortableId::random()));
    let mut store2 = pollster::block_on(super::session_store::SessionStore::open(&dir2)).unwrap();
    let cap2 = locked_ed.capture_session(locked_ed.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store2.checkpoint(&cap2, json!({}).into(), &cancel)).unwrap();
    let tight = crate::MemoryBudget::with_facts(crate::MemoryFacts { override_bytes: Some(1 << 30), ..Default::default() });
    let _drain2 = tight.admit_import(tight.import_headroom_bytes().saturating_sub(128 * 1024)).unwrap();
    let (offer, rec2) = recovered(&mut store2, &tight);
    assert_eq!(offer.unwrap(), locked_text(0));
    assert_eq!(rec2.editor.document().artwork.objects.iter().count(), 1, "tight memory keeps locked current object locked and opens cleanly");
    let _ = (vh, vid, &mut cur_locked_doc, &mut locked_ed, std::fs::remove_dir_all(&dir2));
}

#[test]
fn r14_paste_crc32_colliding_tiles_selections_and_profiles() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let open_ed = |pkg: Vec<u8>| {
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!("package must open editable") };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let paste_first = |src: &crate::Editor, dst: &mut crate::Editor| {
        let occ = src.document().scene().order().iter().copied().find(|&h| {
            matches!(src.document().scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Vector(_) | crate::OccurrenceContent::Objects(_) | crate::OccurrenceContent::Selection(_))
        }).unwrap();
        let (edit, pasted) = dst.import_layers_edit(&src.document().snapshot(), &[occ], None, 0, [0, 0]).unwrap();
        dst.perform(edit).unwrap();
        pasted[0]
    };
    let read_res = |pkg: &[u8], kind: &str| -> Vec<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(pkg)).unwrap();
        let mut m_bytes = Vec::new();
        std::io::Read::read_to_end(&mut archive.by_name("manifest.json").unwrap(), &mut m_bytes).unwrap();
        let manifest: Value = serde_json::from_slice(&m_bytes).unwrap();
        let mut packs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        manifest["resources"].as_array().unwrap().iter().filter(|r| r["type"].as_str() == Some(kind)).map(|r| {
            let pname = r["location"]["pack"].as_str().unwrap().to_string();
            let pack = packs.entry(pname.clone()).or_insert_with(|| {
                let mut buf = Vec::new();
                std::io::Read::read_to_end(&mut archive.by_name(&pname).unwrap(), &mut buf).unwrap();
                buf
            });
            let off: usize = r["location"]["offset"].as_str().unwrap().parse().unwrap();
            let len: usize = r["bytes"].as_str().unwrap().parse().unwrap();
            pack[off..off + len].to_vec()
        }).collect()
    };
    let tile_words = |pkg: &[u8]| -> Vec<String> {
        let mut w: Vec<_> = read_res(pkg, "capy.raster-tile/1").into_iter().map(|e| {
            String::from_utf8_lossy(&lz4_flex::block::decompress(&e, 256 * 256 * 4).unwrap()[..8]).into_owned()
        }).collect();
        w.sort();
        w
    };
    let make_tile_pkg = |base: &[u8], live: bool, pattern: &[u8], fresh_img: bool| -> Vec<u8> {
        let mut pixels = vec![0u8; 256 * 256 * 4];
        pixels[..pattern.len()].copy_from_slice(pattern);
        let enc = lz4_flex::block::compress(&pixels);
        let mut pkg = rewrite_package(base, |m, p| {
            m["document"] = json!(PortableId::random());
            let r = m["resources"].as_array_mut().unwrap().iter_mut().find(|r| r["type"] == "capy.raster-tile/1").unwrap();
            r["crc32"] = json!(format!("{:08x}", crc32fast::hash(&enc)));
            r["bytes"] = json!(enc.len().to_string());
            r["location"]["offset"] = json!(p.len().to_string());
            p.extend_from_slice(&enc);
            if live {
                let image = m["objects"].as_array().unwrap().iter().find(|o| o["type"] == "capy.vector-object/1").unwrap()["data"]["fallback"]["image"].clone();
                let mut st = CheckState::default();
                let story = decode_story(&spec_s(), 0, &mut st).unwrap().unwrap();
                let frame = decode_frame(&spec_f(), 0, &mut st).unwrap().unwrap();
                let mut result = (*decode_result(&spec_r(), &[], &[], Some(&story), Some(&frame), &mut st).unwrap().full.unwrap()).clone();
                result.playback.ink = Box::new([crate::authored::text::ResultDraw::Image { media_key: 0, transform: Affine64::default(), sampling: crate::authored::text::ImageSampling::Linear, cluster: None, glyph: None }]);
                result.playback.silhouette = Box::new([crate::authored::text::CoverageRef::Image(0)]);
                let rb = super::text_result::encode_result(&result);
                let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &rb);
                let t = rec(5, &cat(&[&attr(15, 8, &[0]), &attr(16, 8, &[1]), &attr(18, 0, &spec_f()), &attr(19, 8, &[2])]), 1, 0);
                let cid = append_pack_resource(m, p, "capy.vector-items/1", "capy.vector-records/1", json!({"records": 1}), &t);
                let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
                vo["data"]["items"][1] = json!({"ref": cid});
                vo["data"]["slots"][1] = json!({"ref": rid});
                vo["data"]["slots"].as_array_mut().unwrap().push(image);
            } else {
                let bad_rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &[0u8]);
                let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
                vo["data"]["slots"][1] = json!({"ref": bad_rid});
            }
        });
        if fresh_img {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&pkg)).unwrap();
            let mut m_bytes = Vec::new();
            std::io::Read::read_to_end(&mut archive.by_name("manifest.json").unwrap(), &mut m_bytes).unwrap();
            let m: Value = serde_json::from_slice(&m_bytes).unwrap();
            let old_img = m["objects"].as_array().unwrap().iter().find(|o| o["type"] == "capy.vector-object/1").unwrap()["data"]["fallback"]["image"]["ref"].as_str().unwrap().to_string();
            let new_img = PortableId::random().to_string();
            let mut s = String::from_utf8(m_bytes).unwrap();
            s = s.replace(&old_img, &new_img);
            let pname = m["resources"].as_array().unwrap()[0]["location"]["pack"].as_str().unwrap().to_string();
            let mut pack = Vec::new();
            std::io::Read::read_to_end(&mut archive.by_name(&pname).unwrap(), &mut pack).unwrap();
            let m2: Value = serde_json::from_str(&s).unwrap();
            pkg = rewrite_package(&pkg, |dst_m, dst_p| { *dst_m = m2.clone(); *dst_p = pack.clone(); });
        }
        save_editor(&open_ed(pkg))
    };

    let base_pkg = save_editor(&worked_text_editor());
    for live in [true, false] {
        for fresh_img in [false, true] {
            let a = make_tile_pkg(&base_pkg, live, b"plumless", false);
            let b = make_tile_pkg(&base_pkg, live, b"buckeroo", fresh_img);
            let ta = read_res(&a, "capy.raster-tile/1");
            let tb = read_res(&b, "capy.raster-tile/1");
            assert_eq!(ta[0].len(), tb[0].len());
            assert_eq!(crc32fast::hash(&ta[0]), crc32fast::hash(&tb[0]));
            assert_ne!(ta[0], tb[0]);
            for mode in ["live", "undo", "redo"] {
                let src_a = open_ed(a.clone());
                let src_b = open_ed(b.clone());
                assert_eq!(src_a.document().artwork.vectors.iter().count(), usize::from(live));
                assert_eq!(src_b.document().artwork.vectors.iter().count(), usize::from(live));
                let mut dst = if mode == "live" {
                    src_a
                } else {
                    let mut blank = crate::Editor::new(crate::operation_test_support::document([64, 64], &["blank"]));
                    paste_first(&src_a, &mut blank);
                    if mode == "undo" {
                        let rev = blank.next_history_edit(false).unwrap().clone();
                        blank.perform(rev).unwrap();
                    } else {
                        assert!(blank.undo().unwrap());
                    }
                    blank
                };
                paste_first(&src_b, &mut dst);
                let saved = save_editor(&dst);
                let expect = if mode == "live" { vec!["buckeroo".to_string(), "plumless".to_string()] } else { vec!["buckeroo".to_string()] };
                assert_eq!(tile_words(&saved), expect, "tile paste failed for live={live} fresh_img={fresh_img} mode={mode}");
                let reopened = open_ed(saved);
                assert_eq!(tile_words(&save_editor(&reopened)), expect);
                if mode != "live" {
                    assert!(dst.undo().unwrap());
                    if mode == "undo" {
                        assert!(dst.undo().unwrap());
                        assert_eq!(tile_words(&save_editor(&dst)), vec!["plumless".to_string()]);
                    }
                }
            }
        }
    }

    struct CountingSource { bytes: Arc<[u8]>, reads: Arc<AtomicUsize> }
    impl super::ByteSource for CountingSource {
        fn byte_len(&self) -> u64 { self.bytes.len() as u64 }
        fn resident_bytes(&self) -> usize { 0 }
        fn poll(&self, offset: u64, len: usize) -> Result<super::RangeState, String> {
            self.reads.fetch_add(1, Ordering::Relaxed);
            let start = offset as usize;
            Ok(super::RangeState::Ready(super::ByteRange::new(self.bytes.clone(), start..start + len)?))
        }
    }
    let a = make_tile_pkg(&base_pkg, true, b"plumless", false);
    let b = make_tile_pkg(&base_pkg, true, b"buckeroo", true);
    let open_disk = |raw: Vec<u8>| -> (crate::Editor, Arc<AtomicUsize>) {
        let reads = Arc::new(AtomicUsize::new(0));
        let backing = super::ImmutableBacking::new(Arc::new(CountingSource { bytes: raw.into(), reads: reads.clone() })).unwrap();
        let cancel = AtomicBool::new(false);
        let super::codec::OpenOutcome::Candidate { artwork, .. } = super::codec::open(backing, crate::ProjectLimits::default(), &cancel).unwrap() else { panic!() };
        (crate::Editor::new(crate::Document::from_artwork(artwork).unwrap()), reads)
    };
    let (mut same_dst, same_reads) = open_disk(a.clone());
    let before_same = same_reads.load(Ordering::Relaxed);
    let same_snap = same_dst.document().snapshot();
    let occ = same_dst.document().scene().order().iter().copied().find(|&h| matches!(same_dst.document().scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Vector(_))).unwrap();
    let (edit, _) = same_dst.import_layers_edit(&same_snap, &[occ], None, 0, [0, 0]).unwrap();
    same_dst.perform(edit).unwrap();
    assert_eq!(same_reads.load(Ordering::Relaxed), before_same, "same-file tile paste must not read disk");
    assert_eq!(read_res(&save_editor(&same_dst), "capy.raster-tile/1").len(), 1, "same-file tile paste reuses tile ID");

    let (mut disk_a, reads_a) = open_disk(a);
    let (disk_b, reads_b) = open_disk(b);
    let (ba, bb) = (reads_a.load(Ordering::Relaxed), reads_b.load(Ordering::Relaxed));
    paste_first(&disk_b, &mut disk_a);
    assert_eq!((reads_a.load(Ordering::Relaxed), reads_b.load(Ordering::Relaxed)), (ba, bb), "cross-file tile paste must not read disk");
    assert_eq!(tile_words(&save_editor(&disk_a)), vec!["buckeroo".to_string(), "plumless".to_string()]);

    let make_sel_pkg = |pattern: &[u8], chunk_id: PortableId| -> Vec<u8> {
        let mut words = vec![0u32; 16 * 64];
        words[0] = u32::from_le_bytes(pattern[0..4].try_into().unwrap());
        words[1] = u32::from_le_bytes(pattern[4..8].try_into().unwrap());
        let sel = crate::SelectionPixels::from_verified_words([64, 64], [0, 0, 64, 64], true, words.into(), vec![chunk_id], None).unwrap();
        let mut doc = crate::operation_test_support::document([64, 64], &["Sel"]);
        crate::operation_test_support::saved(&mut doc, "Sel", crate::Selection::pixels(Arc::new(sel)));
        save_editor(&crate::Editor::new(doc))
    };
    let sel_id = PortableId::random();
    let sel_a = make_sel_pkg(b"plumless", sel_id);
    let sel_b = make_sel_pkg(b"buckeroo", sel_id);
    let sa_raw = read_res(&sel_a, "capy.selection-coverage/1");
    let sb_raw = read_res(&sel_b, "capy.selection-coverage/1");
    assert_eq!(sa_raw[0].len(), sb_raw[0].len());
    assert_eq!(crc32fast::hash(&sa_raw[0]), crc32fast::hash(&sb_raw[0]));
    assert_ne!(sa_raw[0], sb_raw[0]);
    for mode in ["live", "undo", "redo", "mem"] {
        let src_b = open_ed(sel_b.clone());
        let mut dst = if mode == "live" {
            open_ed(sel_a.clone())
        } else if mode == "mem" {
            let mut words = vec![0u32; 16 * 64];
            words[0] = u32::from_le_bytes(*b"plum");
            words[1] = u32::from_le_bytes(*b"less");
            let sel = crate::SelectionPixels::from_verified_words([64, 64], [0, 0, 64, 64], true, words.into(), vec![sel_id], None).unwrap();
            let mut doc = crate::operation_test_support::document([64, 64], &["Sel"]);
            crate::operation_test_support::saved(&mut doc, "Sel", crate::Selection::pixels(Arc::new(sel)));
            crate::Editor::new(doc)
        } else {
            let src_a = open_ed(sel_a.clone());
            let mut blank = crate::Editor::new(crate::operation_test_support::document([64, 64], &["blank"]));
            let h = paste_first(&src_a, &mut blank);
            if mode == "undo" {
                let del = blank.document().delete_layers_edit(&[h]).unwrap();
                blank.perform(del).unwrap();
            } else {
                assert!(blank.undo().unwrap());
            }
            blank
        };
        paste_first(&src_b, &mut dst);
        let saved = save_editor(&dst);
        let mut got: Vec<_> = read_res(&saved, "capy.selection-coverage/1").into_iter().map(|e| {
            String::from_utf8_lossy(&lz4_flex::block::decompress(&e, 65536).unwrap()[..8]).into_owned()
        }).collect();
        got.sort();
        let expect = if mode == "live" || mode == "mem" { vec!["buckeroo".to_string(), "plumless".to_string()] } else { vec!["buckeroo".to_string()] };
        assert_eq!(got, expect, "selection chunk collision failed for mode={mode}");
        let _ = open_ed(saved);
    }

    let make_prof_pkg = |pattern: &[u8], prof_id: PortableId, deflate: bool| -> Vec<u8> {
        let mut bytes = vec![0u8; 256];
        bytes[..pattern.len()].copy_from_slice(pattern);
        let prof = if deflate { r9_deflate(bytes).alias(prof_id) } else { Resource::with_id(prof_id, bytes.into()) };
        let mut src = (*crate::color::source::rgba8_source([8, 8], |_, _| [10, 20, 30, 255])).clone();
        src.interpretation.profile = crate::color::ColorProfile::Icc(prof);
        let img = Image::new(Arc::new(src));
        let mut doc = crate::operation_test_support::document([64, 64], &["bg"]);
        let (_, edit) = doc.create_object_layer_edit("Pic", crate::authored::ImageObject::new(img), None, 0).unwrap();
        doc.apply(edit).unwrap();
        save_editor(&crate::Editor::new(doc))
    };
    let prof_id = PortableId::random();
    let prof_a = make_prof_pkg(b"plumless", prof_id, false);
    let prof_b = make_prof_pkg(b"buckeroo", prof_id, false);
    let pa_raw = read_res(&prof_a, "capy.icc/1");
    let pb_raw = read_res(&prof_b, "capy.icc/1");
    assert_eq!(pa_raw[0].len(), pb_raw[0].len());
    assert_eq!(crc32fast::hash(&pa_raw[0]), crc32fast::hash(&pb_raw[0]));
    assert_ne!(pa_raw[0], pb_raw[0]);
    let mut dst_prof = open_ed(prof_a);
    let src_prof = open_ed(prof_b);
    paste_first(&src_prof, &mut dst_prof);
    let saved_prof = save_editor(&dst_prof);
    let reopened_prof = open_ed(saved_prof);
    let mut prof_words: Vec<String> = reopened_prof.document().artwork.objects.iter().map(|(_, _, o)| match &o.image.interpretation.profile {
        crate::color::ColorProfile::Icc(b) => String::from_utf8_lossy(&b[..8]).into_owned(),
        _ => panic!("expected ICC profile"),
    }).collect();
    prof_words.sort();
    assert_eq!(prof_words, vec!["buckeroo".to_string(), "plumless".to_string()]);

    let prof_c = make_prof_pkg(b"plumless", prof_id, false);
    let prof_d = make_prof_pkg(b"plumless", prof_id, true);
    let mut dst_enc = open_ed(prof_c);
    paste_first(&open_ed(prof_d), &mut dst_enc);
    let _ = open_ed(save_editor(&dst_enc));
}

#[test]
fn r14_recovery_promotes_only_current_and_keeps_sound_with_faulty_undo_safe() {
    let open_ed = |pkg: Vec<u8>| {
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(pkg) else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let make_vo = |s: Resource<[u8]>, r: Resource<[u8]>, id: u64| VectorObject::with_slots(
        VectorObject::from_records(vec![Record::Text(Box::new(TextItem::new(ItemId(id), 0, 1, spec_f().into())))]).chunks().to_vec(),
        Arc::from([Slot::TextStory(s), Slot::TextResult(r)]),
    ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let old_locked = |pad: usize| -> crate::Editor {
        let mut s = spec_s();
        if pad > 0 { s.extend(attr(31, 0, &vec![0u8; pad])); }
        let good = open_ed(save_editor(&r9_editor(make_vo(r9_deflate(s.clone()), Resource::from(spec_r()), 1))));
        let locked_pkg = rewrite_package(&save_editor(&r9_editor(make_vo(r9_deflate(s), Resource::from(spec_r()), 1))), |m, p| {
            let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &[0u8]);
            let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
            vo["data"]["slots"][1] = json!({"ref": rid});
        });
        let mut locked = open_ed(locked_pkg).document().clone();
        let (oh, _, _) = locked.artwork.objects.iter().next().unwrap();
        locked.artwork.objects.get_mut(oh).unwrap().vector.as_mut().unwrap().1 = r9_first_vo(&good).slots().clone();
        crate::operation_test_support::refresh(&mut locked);
        crate::Editor::new(locked)
    };
    let paste_layer = |src: &crate::Editor, dst: &mut crate::Editor| {
        let occ = src.document().scene().order().iter().copied().find(|&h| {
            matches!(src.document().scene().occurrence(h).unwrap().content, crate::OccurrenceContent::Vector(_) | crate::OccurrenceContent::Objects(_))
        }).unwrap();
        let (edit, pasted) = dst.import_layers_edit(&src.document().snapshot(), &[occ], None, 0, [0, 0]).unwrap();
        dst.perform(edit).unwrap();
        pasted[0]
    };
    let cancel = AtomicBool::new(false);

    for rounds in [1u64, 2] {
        let src = old_locked(0);
        let mut e = crate::Editor::new(crate::operation_test_support::document([64, 64], &["blank"]));
        paste_layer(&src, &mut e);
        assert!(e.undo().unwrap());
        let dir = std::env::temp_dir().join(format!("capy-r14-twice-{rounds}-{}", PortableId::random()));
        let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
        let cap = e.capture_session(e.capture(1, Default::default()).unwrap()).unwrap();
        pollster::block_on(store.checkpoint(&cap, json!({"n": 0}).into(), &cancel)).unwrap();
        drop(store);
        let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
        let mut a = pollster::block_on(store.load(crate::ProjectLimits::default(), &cancel)).unwrap().unwrap().editor;
        assert_eq!(a.redo_len(), 1);
        let mut last_gen = None;
        for n in 1..=rounds {
            let live = worked_text_editor();
            paste_layer(&live, &mut a);
            let cap = a.capture_session(a.capture(1 + n, Default::default()).unwrap()).unwrap();
            let saved = pollster::block_on(store.checkpoint(&cap, json!({"n": n}).into(), &cancel)).unwrap();
            let gen_raw: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("generations/{saved}.json"))).unwrap()).unwrap();
            let objs: BTreeSet<&str> = gen_raw["session"]["layout"]["objects"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            let vecs: BTreeSet<&str> = gen_raw["session"]["layout"]["vectors"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            assert!(objs.is_disjoint(&vecs), "objects and vectors tables must never share an ID");
            last_gen = Some(saved);
        }
        drop(a);
        drop(store);
        let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
        let reopened = pollster::block_on(store.load(crate::ProjectLimits::default(), &cancel)).unwrap().unwrap();
        assert_eq!(store.loaded_generation(), last_gen);
        assert_eq!(reopened.editor.document().artwork.vectors.iter().count(), rounds as usize);
        let _ = std::fs::remove_dir_all(&dir);
    }

    for pad in [0usize, 256 * 1024] {
        for mode in ["undo", "redo", "live"] {
            let src = old_locked(pad);
            let mut e = crate::Editor::new(crate::operation_test_support::document([64, 64], &["blank"]));
            paste_layer(&src, &mut e);
            if mode == "undo" {
                let rev = e.next_history_edit(false).unwrap().clone();
                e.perform(rev).unwrap();
            } else if mode == "redo" {
                assert!(e.undo().unwrap());
            }
            let dir = std::env::temp_dir().join(format!("capy-r14-promote-{pad}-{mode}-{}", PortableId::random()));
            let mut store = pollster::block_on(super::session_store::SessionStore::open(&dir)).unwrap();
            let cap = e.capture_session(e.capture(1, Default::default()).unwrap()).unwrap();
            pollster::block_on(store.checkpoint(&cap, json!({}).into(), &cancel)).unwrap();
            for k in [128u64, 1024, 4096] {
                let budget = crate::MemoryBudget::with_facts(crate::MemoryFacts { override_bytes: Some(1 << 30), ..Default::default() });
                let _drain = budget.admit_import(budget.import_headroom_bytes().saturating_sub(k * 1024)).unwrap();
                let (offer, rec) = recovered(&mut store, &budget);
                let mut rec = rec.editor;
                if mode == "live" { assert_eq!(offer, (pad > 0 && k < 1024).then_some(locked_text(1)), "pad={pad} k={k}"); }
                let dir_re = std::env::temp_dir().join(format!("capy-r14-recheck-{}", PortableId::random()));
                let mut store_re = pollster::block_on(super::session_store::SessionStore::open(&dir_re)).unwrap();
                let cap_re = rec.capture_session(rec.capture(2, Default::default()).unwrap()).unwrap();
                pollster::block_on(store_re.checkpoint(&cap_re, json!({}).into(), &cancel)).unwrap();
                let again = pollster::block_on(store_re.load(crate::ProjectLimits::default(), &cancel)).unwrap().unwrap().editor;
                if mode == "live" {
                    assert_eq!(again.document().artwork.vectors.iter().count(), 1, "reopening live object with full memory promotes cleanly (pad={pad} k={k})");
                } else {
                    assert_eq!(again.document().artwork, rec.document().artwork);
                }
                let _ = std::fs::remove_dir_all(&dir_re);
                if mode == "live" && (pad == 0 || k >= 1024) {
                    assert_eq!(rec.document().artwork.vectors.iter().count(), 1, "live locked object promotes when memory permits (pad={pad} k={k})");
                    assert_eq!(rec.document().artwork.objects.iter().count(), 0);
                } else if mode == "live" {
                    assert_eq!(rec.document().artwork.objects.iter().count(), 1, "low memory keeps live locked object locked (pad={pad} k={k})");
                } else {
                    if mode == "undo" { assert!(rec.undo().unwrap()); } else { assert!(rec.redo().unwrap()); }
                    assert_eq!(rec.document().artwork.objects.iter().count(), 1, "undo/redo locked object stays locked until saved and reopened");
                    let reopened_pkg = open_ed(save_editor(&rec));
                    assert_eq!(reopened_pkg.document().artwork.vectors.iter().count(), 1, "saved undo/redo object reopens editable");
                }
            }
            if mode == "live" && pad > 0 {
                use super::session_store::tests::{Reclaim, bounded, limited, warm_cache};
                let mask = crate::SelectionPixels::bytes([64; 2], [0, 0, 64, 64], vec![0x0101_0101; 16 * 64]).unwrap();
                let select = e.document().selection_edit(crate::selection::SelectionTarget::Current, crate::Selection::pixels(Arc::new(mask))).unwrap();
                e.perform(select).unwrap();
                let cap = e.capture_session(e.capture(1, Default::default()).unwrap()).unwrap();
                pollster::block_on(store.checkpoint(&cap, json!({}).into(), &cancel)).unwrap();
                let texts = |session: super::session::OpenSession| session.editor.document().artwork.vectors.iter().count();
                let locked = |refusal: &super::session_store::Refusal| refusal.cause == crate::MEMORY_BUDGET_EXCEEDED && refusal.copy == Some(locked_text(2));
                let mut opened = |free: u64| {
                    let budget = limited(1 << 30);
                    let _drain = budget.admit_import(budget.import_headroom_bytes() - free).unwrap();
                    pollster::block_on(store.load_with_budget(crate::ProjectLimits::default(), &cancel, budget)).map(|session| texts(session.unwrap()))
                };
                let (mut short, mut enough) = (128 * 1024, 1024 * 1024);
                while enough - short > 1 {
                    let free = u64::midpoint(short, enough);
                    if opened(free) == Ok(1) { enough = free; } else { short = free; }
                }
                for free in [128 * 1024, short] {
                    let refused = opened(free);
                    assert!(refused.as_ref().is_err_and(locked), "{free} bytes: locked text isn't a complete restore: {refused:?}");
                }
                assert_eq!(opened(enough), Ok(1));
                bounded(move || {
                    let mut editable = |answer, cancel: &AtomicBool| {
                        let budget = limited(1 << 30);
                        let asked = warm_cache(&budget, 128 * 1024, answer);
                        let restored = pollster::block_on(store.load_with_budget(crate::ProjectLimits::default(), cancel, budget));
                        assert!(asked.load(std::sync::atomic::Ordering::Acquire) > 0, "text was locked without asking for memory");
                        restored.map(|session| texts(session.unwrap()))
                    };
                    let (never, cancel) = (AtomicBool::new(false), Arc::new(AtomicBool::new(false)));
                    assert_eq!(editable(Reclaim::Frees, &never), Ok(1), "text stayed locked with memory that could be freed");
                    assert!(editable(Reclaim::Declines, &never).as_ref().is_err_and(locked));
                    assert!(editable(Reclaim::Cancels(cancel.clone()), &cancel).is_err_and(|refusal| refusal.copy.is_none()), "a cancelled restore opened");
                });
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    let faulty_pkg = rewrite_package(&save_editor(&r9_editor(make_vo(Resource::from(spec_s()), Resource::from(spec_r()), 1))), |m, p| {
        let rid = append_pack_resource(m, p, "capy.text-result/1", "raw", json!({}), &[0u8]);
        let vo = m["objects"].as_array_mut().unwrap().iter_mut().find(|o| o["type"] == "capy.vector-object/1").unwrap();
        vo["data"]["slots"][1] = json!({"ref": rid});
    });
    let sound_ed = open_ed(save_editor(&r9_editor(make_vo(Resource::from(spec_s()), Resource::from(spec_r()), 1))));
    let mut mixed_ed = open_ed(faulty_pkg);
    let (oh, oid, old_obj) = mixed_ed.document().artwork.objects.iter().next().unwrap();
    let mut sound_locked = old_obj.clone();
    sound_locked.vector.as_mut().unwrap().1 = r9_first_vo(&sound_ed).slots().clone();
    let change = crate::Edit::ImageObject(crate::authored::RecordChange { handle: oh, id: oid, value: Some(sound_locked) });
    mixed_ed.perform(change).unwrap();
    assert_eq!(mixed_ed.undo_len(), 1);
    let dir_mix = std::env::temp_dir().join(format!("capy-r14-sound-faulty-undo-{}", PortableId::random()));
    let mut store_mix = pollster::block_on(super::session_store::SessionStore::open(&dir_mix)).unwrap();
    let cap_mix = mixed_ed.capture_session(mixed_ed.capture(1, Default::default()).unwrap()).unwrap();
    pollster::block_on(store_mix.checkpoint(&cap_mix, json!({}).into(), &cancel)).unwrap();
    drop(store_mix);
    let mut store_mix = pollster::block_on(super::session_store::SessionStore::open(&dir_mix)).unwrap();
    let mut rec_mix = pollster::block_on(store_mix.load(crate::ProjectLimits::default(), &cancel)).unwrap().unwrap().editor;
    assert_eq!(rec_mix.undo_len(), 1, "sound-in-current with faulty-in-undo must recover with undo intact");
    assert_eq!(rec_mix.document().artwork.objects.iter().count(), 1);
    let reopened_cur = open_ed(save_editor(&rec_mix));
    assert_eq!(reopened_cur.document().artwork.vectors.iter().count(), 1, "saving current state opens editable");
    assert!(rec_mix.undo().unwrap());
    assert_eq!(rec_mix.document().artwork.objects.iter().count(), 1);
    let reopened_undo = open_ed(save_editor(&rec_mix));
    assert_eq!(reopened_undo.document().artwork.objects.iter().count(), 1, "faulty undo state remains locked");
    let _ = std::fs::remove_dir_all(&dir_mix);
}

#[test]
fn r14_linked_text_per_axis_path_space_comparison() {
    let tr = |x: f64, y: f64| Affine64([1., 0., 0., 1., x, y]);
    let open_linked = |body: bool, tm: Affine64, group_offset: Option<[f64; 2]>, path_offset: Option<[f64; 2]>, curved: bool| -> crate::Editor {
        let mut p = if curved {
            let a0 = crate::authored::vector::Anchor::new([0., 0.], [0., 0.], [4., 0.], crate::authored::vector::AnchorKind::CORNER);
            let a1 = crate::authored::vector::Anchor::new([10., 0.], [-4., 0.], [0., 4.], crate::authored::vector::AnchorKind::CORNER);
            let a2 = crate::authored::vector::Anchor::new([10., 10.], [0., -4.], [-4., 0.], crate::authored::vector::AnchorKind::CORNER);
            let a3 = crate::authored::vector::Anchor::new([0., 10.], [4., 0.], [0., -4.], crate::authored::vector::AnchorKind::CORNER);
            PathItem::new(ItemId(2), Arc::new(PathGeometry::new(vec![crate::authored::vector::Subpath::new(&[a0, a1, a2, a3], true)]).unwrap()), Arc::new(Style::default()))
        } else {
            PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default()))
        };
        if body {
            let far = path_offset.map_or(0., |o| o[0]);
            p.balloon = Some(Arc::new(BalloonRecipe {
                next_key: 2,
                bodies: Box::new([BalloonBody { key: 1, frame: [far, 0., 10., 10.], rotation: 0., pin: [far + 5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse }]),
                tails: Box::default(),
            }));
        } else if let Some([px, py]) = path_offset {
            p = p.transformed(tr(px, py), true).unwrap();
        }
        let frame = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: u64::from(body) }]), padding: Padding::Disk(0.) }]);
        let mut t = TextItem::new(ItemId(1), 0, 1, super::text_frame::encode_frame(&frame).into());
        t.links = Box::new([ItemId(2)]);
        t.placement = tm;
        let records = if let Some([gx, gy]) = group_offset {
            let mut g = GroupItem::new(ItemId(4));
            g.placement = tr(gx, gy);
            vec![Record::Group(g), Record::Text(Box::new(t)), Record::Path(p), Record::End]
        } else {
            vec![Record::Text(Box::new(t)), Record::Path(p)]
        };
        let vo = VectorObject::with_slots(
            VectorObject::from_records(records).chunks().to_vec(),
            Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(save_editor(&r9_editor(vo))) else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let move_pair = |e: &mut crate::Editor, mt: Affine64, mp: Affine64| {
        let v = r9_first_vo(e);
        let (ti, pi) = (v.find(ItemId(1)).unwrap(), v.find(ItemId(2)).unwrap());
        let mut t = v.record(ti).unwrap().text().unwrap().clone();
        let p = v.record(pi).unwrap().path().unwrap().transformed(mp, true).unwrap();
        t.placement = mt.compose(t.placement);
        r9_apply(e, v.replace([(ti, Some(Record::Text(Box::new(t)))), (pi, Some(Record::Path(p)))]))
    };

    let d = 1. / 256.;
    let mut e_drift = open_linked(false, Affine64::default(), None, None, false);
    assert!(move_pair(&mut e_drift, tr(0., 1.), tr(d, 1.)).is_err(), "steps-drift must be refused on first step");

    let mut e_aniso = open_linked(false, Affine64([1. / 1024., 0., 0., 1., 0., 0.]), None, None, false);
    assert!(move_pair(&mut e_aniso, tr(1., 0.), tr(1., 3.)).is_err(), "steps-aniso must be refused");

    let x22 = 4_194_304.0;
    let mut e_edge = open_linked(false, Affine64([2f64.powi(-26), 0., 0., 1., x22, 0.]), Some([-x22, 0.]), Some([x22, 0.]), false);
    let v = r9_first_vo(&e_edge);
    let ti = v.find(ItemId(1)).unwrap();
    let mut t = v.record(ti).unwrap().text().unwrap().clone();
    t.placement.0[5] += 9.;
    assert!(r9_apply(&mut e_edge, v.replace([(ti, Some(Record::Text(Box::new(t))))])).is_err(), "edge-4194304 must be refused");

    let x48 = 2f64.powi(48);
    let mut e_farbody = open_linked(true, tr(x48, 0.), Some([-x48, 0.]), Some([x48, 0.]), false);
    let v = r9_first_vo(&e_farbody);
    let ti = v.find(ItemId(1)).unwrap();
    let mut t = v.record(ti).unwrap().text().unwrap().clone();
    t.placement = tr(x48, 9.);
    assert!(r9_apply(&mut e_farbody, v.replace([(ti, Some(Record::Text(Box::new(t))))])).is_err(), "farbody-48 must be refused");

    let mut e_round = open_linked(false, Affine64::default(), None, None, false);
    for _ in 0..16 {
        move_pair(&mut e_round, tr(d * 0.51, 0.), tr(d * 0.51, 0.)).expect("steps-round shared move within 1/512 px must pass");
    }

    let mut e_eq = open_linked(false, Affine64::default(), None, None, false);
    assert!(move_pair(&mut e_eq, Affine64::default(), tr(d, 0.)).is_err(), "equal matrices must require exact geometry");

    let mut e_curve = open_linked(false, Affine64::default(), None, None, true);
    let (s, c) = 0.3f64.sin_cos();
    let rot = Affine64([c, s, -s, c, 25., -12.]);
    move_pair(&mut e_curve, rot, rot).expect("rotating curved path and text together must pass within 1/512 px per handle axis");
    let v = r9_first_vo(&e_curve);
    let (ti, pi) = (v.find(ItemId(1)).unwrap(), v.find(ItemId(2)).unwrap());
    let mut t = v.record(ti).unwrap().text().unwrap().clone();
    t.placement = tr(0., 1.).compose(t.placement);
    let mut p = v.record(pi).unwrap().path().unwrap().transformed(tr(0., 1.), true).unwrap();
    let mut sp = p.geometry.subpaths()[0].to_vec();
    sp[0] = sp[0].with_out_handle([sp[0].out_handle()[0] + d, sp[0].out_handle()[1]]);
    p.geometry = Arc::new(PathGeometry::new(vec![crate::authored::vector::Subpath::new(&sp, true)]).unwrap());
    assert!(r9_apply(&mut e_curve, v.replace([(ti, Some(Record::Text(Box::new(t)))), (pi, Some(Record::Path(p)))])).is_err(), "shifting handle by 1/256 px during shared move must be refused");

    let mut e_body_far = open_linked(true, Affine64::default(), None, None, false);
    let far_rot = Affine64([c, s, -s, c, 8e6, 8e6]);
    move_pair(&mut e_body_far, far_rot, far_rot).expect("balloon body similarity at 8e6 must pass");
}

#[test]
fn r14_group_cuts_around_text_linked_and_owned() {
    let tr = |x: f64, y: f64| Affine64([1., 0., 0., 1., x, y]);
    let setup = |frame: Frame, linked: bool, cut: bool| -> crate::Editor {
        let mut t = TextItem::new(ItemId(1), 0, 1, super::text_frame::encode_frame(&frame).into());
        if linked { t.links = Box::new([ItemId(2)]); }
        let mut g = GroupItem::new(ItemId(4));
        if cut { g.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero))); }
        let mut records = vec![Record::Group(g), Record::Text(Box::new(t)), Record::End];
        if linked { records.push(Record::Path(PathItem::new(ItemId(2), Arc::new(rect_geo(0., 0., 10., 10.)), Arc::new(Style::default())))); }
        let vo = VectorObject::with_slots(
            VectorObject::from_records(records).chunks().to_vec(),
            Arc::from([Slot::TextStory(Resource::from(spec_s())), Slot::TextResult(Resource::from(spec_r()))]),
        ).with_captured_fallback(test_img(), Affine64::default()).unwrap();
        let super::codec::OpenOutcome::Candidate { artwork, .. } = open_outcome(save_editor(&r9_editor(vo))) else { panic!() };
        crate::Editor::new(crate::Document::from_artwork(artwork).unwrap())
    };
    let linked_frame = Frame::area(vec![Region { operands: Box::new([Operand::Linked { link: 0, part_key: 0 }]), padding: Padding::Disk(0.) }]);
    let owned_frame = Frame::area(vec![Region { operands: Box::new([Operand::Owned { geometry: Arc::new(rect_geo(0., 0., 10., 10.)), rule: FillRule::NonZero, transform: Affine64::default() }]), padding: Padding::Disk(0.) }]);

    for (name, frame, linked) in [("linked", linked_frame, true), ("owned", owned_frame, false)] {
        let mut e_shift = setup(frame.clone(), linked, true);
        let v = r9_first_vo(&e_shift);
        let gi = v.find(ItemId(4)).unwrap();
        let mut g = v.record(gi).unwrap().group().unwrap().clone();
        g.clip = Some(Arc::new((rect_geo(30., 30., 40., 40.), FillRule::NonZero)));
        assert!(r9_apply(&mut e_shift, v.replace([(gi, Some(Record::Group(g)))])).is_err(), "{name}: shifting text parent cut must be refused");

        let mut e_add = setup(frame.clone(), linked, false);
        let v = r9_first_vo(&e_add);
        let gi = v.find(ItemId(4)).unwrap();
        let mut g = v.record(gi).unwrap().group().unwrap().clone();
        g.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero)));
        assert!(r9_apply(&mut e_add, v.replace([(gi, Some(Record::Group(g)))])).is_err(), "{name}: adding text parent cut must be refused");

        let mut e_rule = setup(frame.clone(), linked, true);
        let v = r9_first_vo(&e_rule);
        let gi = v.find(ItemId(4)).unwrap();
        let mut g = v.record(gi).unwrap().group().unwrap().clone();
        g.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::EvenOdd)));
        assert!(r9_apply(&mut e_rule, v.replace([(gi, Some(Record::Group(g)))])).is_err(), "{name}: changing text parent cut fill rule must be refused");

        let mut e_move_t = setup(frame.clone(), linked, true);
        let v = r9_first_vo(&e_move_t);
        let ti = v.find(ItemId(1)).unwrap();
        let mut t = v.record(ti).unwrap().text().unwrap().clone();
        t.placement = tr(5., 0.);
        assert!(r9_apply(&mut e_move_t, v.replace([(ti, Some(Record::Text(Box::new(t))))])).is_err(), "{name}: moving text relative to parent cut must be refused");
    }

    let mut e_owned_grp = setup(Frame::area(vec![Region { operands: Box::new([Operand::Owned { geometry: Arc::new(rect_geo(0., 0., 10., 10.)), rule: FillRule::NonZero, transform: Affine64::default() }]), padding: Padding::Disk(0.) }]), false, true);
    let v = r9_first_vo(&e_owned_grp);
    let gi = v.find(ItemId(4)).unwrap();
    let mut g = v.record(gi).unwrap().group().unwrap().clone();
    g.placement = tr(40., -20.);
    r9_apply(&mut e_owned_grp, v.replace([(gi, Some(Record::Group(g)))])).expect("moving clipped group containing owned-region text must pass");

    let mut e_owned_uncut = setup(Frame::area(vec![Region { operands: Box::new([Operand::Owned { geometry: Arc::new(rect_geo(0., 0., 10., 10.)), rule: FillRule::NonZero, transform: Affine64::default() }]), padding: Padding::Disk(0.) }]), false, false);
    let v = r9_first_vo(&e_owned_uncut);
    let ti = v.find(ItemId(1)).unwrap();
    let mut t = v.record(ti).unwrap().text().unwrap().clone();
    t.placement = tr(15., 5.);
    r9_apply(&mut e_owned_uncut, v.replace([(ti, Some(Record::Text(Box::new(t))))])).expect("moving owned-region text inside unclipped group must pass");

    for plain in [Frame::point(), Frame::box_frame(100., 50.)] {
        let mut e_plain = setup(plain, false, false);
        let v = r9_first_vo(&e_plain);
        let gi = v.find(ItemId(4)).unwrap();
        let mut g = v.record(gi).unwrap().group().unwrap().clone();
        g.clip = Some(Arc::new((rect_geo(0., 0., 10., 10.), FillRule::NonZero)));
        r9_apply(&mut e_plain, v.replace([(gi, Some(Record::Group(g)))])).expect("group cut does not constrain point or plain box text");
    }
}
