use super::text_frame::{decode_balloon, encode_balloon, encode_frame};
use super::text_result::{decode_result_independent, encode_result, validate_result_in_memory};
use super::text_story::{decode_font_descriptor, encode_font_descriptor, encode_story};
use super::text_tests::{decode_frame, decode_result, decode_story};
use super::text_wire::{SetReader, WireWriter, decode_gradient, decode_step_op, encode_gradient, encode_step_op};
use super::vector_records::{self, Reading};
use crate::authored::{
    Affine64, EncodedBytes, Image, PortableId, Resource, ResourceEncoding,
    text::*,
    vector::{Anchor, Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Slot, Stroke, Style, Subpath, VectorObject},
};
use crate::color::RgbColor;
use std::collections::BTreeMap;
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
fn len_b(unit: u8, val: f64) -> Vec<u8> { cat(&[&[unit], &q(&[val])]) }
fn rec(kind: u64, props: &[u8], id: u64, flags: u64) -> Vec<u8> {
    cat(&[&u((kind << 4) | flags), &u(id), &blob(props)])
}
fn draw_op(op: u8, body: &[u8]) -> Vec<u8> { cat(&[&[op], &blob(body)]) }
fn cov(refs: &[(u8, u64)]) -> Vec<u8> {
    let mut out = u(refs.len() as u64);
    for &(k, i) in refs { out.push(k); out.extend(u(i)); }
    out
}
fn color18(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> {
    cat(&[&[0, 0], &h(r), &h(g), &h(b), &h(a)])
}
fn color_rec(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> {
    rec(4, &attr(13, 0, &color18(r, g, b, a)), 0, 0)
}
fn fill_color(r: f32, g: f32, b: f32, a: f32) -> Vec<u8> {
    rec(2, &attr(7, 12, &color_rec(r, g, b, a)), 0, 0)
}
fn stroke_color(r: f32, g: f32, b: f32, a: f32, width_u: u64) -> Vec<u8> {
    rec(3, &cat(&[&attr(7, 12, &color_rec(r, g, b, a)), &attr(8, 0, &u(width_u))]), 0, 0)
}
fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("")
}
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

fn rect_path_geo(x: f64, y: f64, w: f64, h: f64) -> PathGeometry {
    PathGeometry::new(vec![Subpath::new(&[
        Anchor::corner([x, y]),
        Anchor::corner([x + w, y]),
        Anchor::corner([x + w, y + h]),
        Anchor::corner([x, y + h]),
    ], true)]).unwrap()
}

fn line_path_geo(pts: &[[f64; 2]], closed: bool) -> PathGeometry {
    PathGeometry::new(vec![Subpath::new(&pts.iter().map(|&p| Anchor::corner(p)).collect::<Vec<_>>(), closed)]).unwrap()
}

fn save_editor(editor: &crate::Editor) -> Vec<u8> {
    let cancel = AtomicBool::new(false);
    let capture = editor.capture(1, Default::default()).unwrap();
    let mut bytes = Vec::new();
    super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut bytes, &cancel).unwrap();
    bytes
}

fn open_artwork(bytes: Vec<u8>) -> crate::Artwork {
    let cancel = AtomicBool::new(false);
    let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(bytes))).unwrap();
    match super::codec::open(backing, Default::default(), &cancel).unwrap() {
        super::codec::OpenOutcome::Candidate { artwork, .. } => artwork,
        other => panic!("expected Candidate, got {other:?}"),
    }
}

fn deflate_resource(raw: &[u8]) -> Resource<[u8]> {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    enc.write_all(raw).unwrap();
    let compressed = enc.finish().unwrap();
    Resource::with_id_and_encoded(
        PortableId::random(),
        Arc::from(raw),
        EncodedBytes { encoding: ResourceEncoding::Deflate, bytes: Arc::from(compressed) },
    )
}

fn min_story_bytes(text: &str) -> Vec<u8> {
    let d = attr(1, 0, &seq(&[&blob(b"TestSans")]));
    let c = attr(1, 0, &u(0));
    let runs = if text.is_empty() { seq(&[]) } else { seq(&[&cat(&[&u(text.len() as u64), &u(0)])]) };
    let para_count = text.bytes().filter(|&b| b == b'\n').count() + 1;
    let p_row = cat(&[&u(0), &u(0)]);
    let p_refs: Vec<&[u8]> = vec![p_row.as_slice(); para_count];
    cat(&[
        &attr(1, 0, text.as_bytes()),
        &attr(2, 0, &seq(&[&blob(&d)])),
        &attr(3, 0, &seq(&[&blob(&c)])),
        &attr(4, 0, &seq(&[&blob(b"")])),
        &attr(5, 0, &runs),
        &attr(6, 0, &seq(&p_refs)),
    ])
}

fn min_result_bytes(text_len: u64) -> Vec<u8> {
    let outline = cat(&[&[0], &u(1), &h(0.), &h(0.), &u(2), &[0], &h(1.), &h(0.), &[0], &h(0.), &h(1.)]);
    let inst = cat(&[&u(0), &[0, 0], &q(&[1., 0., 0., 1., 0., 0.])]);
    let draw = draw_op(0, &cat(&[&cov(&[(0, 0)]), &blob(&fill_color(0., 0., 0., 1.))]));
    let d = attr(1, 0, &seq(&[&blob(b"TestSans")]));
    let face = cat(&[&blob(&d), &[0, 0, 2]]);
    let frag = cat(&[&u(0), &u(text_len), &[0], &q(&[0., 16., 1., 0., 16., 4.]), &u(0), &u(0)]);
    let stop0 = cat(&[&u(0), &q(&[0., 16.]), &[1]]);
    let stop1 = cat(&[&u(text_len), &q(&[10., 16.]), &[0]]);
    let clust = cat(&[&u(0), &u(0), &u(text_len), &[0, 1], &u(0), &[0], &q(&[0., 16., 10., 0.]), &seq(&[&stop0, &stop1])]);
    cat(&[
        &attr(1, 0, &cat(&[&u(0), &u(text_len)])),
        &attr(2, 0, &cat(&[&[0], &blob(b"test/1"), &blob(b"fixture/1"), &blob(b""), &[0]])),
        &attr(3, 0, &seq(&[&face])),
        &attr(4, 0, &seq(&[&frag])),
        &attr(5, 0, &seq(&[&clust])),
        &attr(6, 0, &seq(&[&outline])),
        &attr(7, 0, &seq(&[&inst])),
        &attr(8, 0, &seq(&[&draw])),
        &attr(9, 0, &cov(&[(0, 0)])),
        &attr(10, 0, &q(&[1.])),
    ])
}

#[test]
fn done_means_1_nothing_is_lost_across_move_duplicate_copy_and_reopen() {
    let base_s = min_story_bytes("AB");
    let base_f = attr(1, 0, &[0]);
    let base_r = min_result_bytes(2);
    let unk_attr = attr(31, 0, b"future-val");
    let box_f = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[40., 20.]))]);
    let path_curve = vector_records::encode_geometry(&line_path_geo(&[[0., 0.], [40., 0.]], false));
    let path_f = cat(&[&attr(1, 0, &[2]), &attr(3, 0, &path_curve)]);
    let area_op = cat(&[&[1], &u(0), &u(0)]);
    let area_f = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&area_op]), &[1], &q(&[0.])])]))]);

    let make_s_with_d = |d_extra: &[u8]| {
        let d = cat(&[&attr(1, 0, &seq(&[&blob(b"A")])), d_extra]);
        with_fields(&base_s, &[(2, 0, Some(&seq(&[&blob(&d)])))])
    };
    let make_s_with_c = |c_extra: &[u8]| {
        let c = cat(&[&attr(1, 0, &u(0)), c_extra]);
        with_fields(&base_s, &[(3, 0, Some(&seq(&[&blob(&c)])))])
    };
    let make_s_with_p = |p_extra: &[u8]| {
        with_fields(&base_s, &[(4, 0, Some(&seq(&[&blob(p_extra)])))])
    };
    let make_s_with_span = |kind: u8, body: &[u8]| {
        let sp = cat(&[&u(1), &[kind], &u(0), &u(1), &blob(body)]);
        with_fields(&base_s, &[(7, 0, Some(&seq(&[&sp]))), (9, 0, Some(&u(2)))])
    };

    type VariantCase<'a> = (&'a str, Vec<u8>, Vec<u8>, Vec<u8>, bool);
    let mut variants: Vec<VariantCase<'_>> = vec![
        ("S top-level unknown field", cat(&[&base_s, &unk_attr]), base_f.clone(), base_r.clone(), true),
        ("D unknown field", make_s_with_d(&unk_attr), base_f.clone(), base_r.clone(), true),
        ("D7 unknown slant enum", make_s_with_d(&attr(7, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("C unknown field", make_s_with_c(&unk_attr), base_f.clone(), base_r.clone(), true),
        ("C6 unknown kerning enum", make_s_with_c(&attr(6, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("C13 unknown synthesis bit", make_s_with_c(&attr(13, 0, &[4])), base_f.clone(), base_r.clone(), true),
        ("C14 unknown decoration bit", make_s_with_c(&attr(14, 0, &[8])), base_f.clone(), base_r.clone(), true),
        ("C20 unknown emphasis kind", make_s_with_c(&attr(20, 0, &[9, 0])), base_f.clone(), base_r.clone(), true),
        ("C3 unknown paint record", make_s_with_c(&attr(3, 0, &rec(77, &attr(99, 1, b"x"), 0, 1))), base_f.clone(), base_r.clone(), true),
        ("P unknown field", make_s_with_p(&unk_attr), base_f.clone(), base_r.clone(), true),
        ("P1 unknown align enum", make_s_with_p(&attr(1, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("S7 unknown span kind", make_s_with_span(9, &unk_attr), base_f.clone(), base_r.clone(), true),
        ("S7.0 unknown field", make_s_with_span(0, &cat(&[&attr(1, 0, &u(1)), &unk_attr])), base_f.clone(), base_r.clone(), true),
        ("S7.1 unknown field", make_s_with_span(1, &unk_attr), base_f.clone(), base_r.clone(), true),
        ("S7.1.1 unknown unit enum", make_s_with_span(1, &attr(1, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("S7.1.8 unknown paint record", make_s_with_span(1, &attr(8, 0, &cat(&[&rec(77, b"", 0, 1), &rec(6, b"", 0, 0)]))), base_f.clone(), base_r.clone(), true),
        ("S7.1.9 unknown replacement kind", make_s_with_span(1, &attr(9, 0, &[9, 1, 2])), base_f.clone(), base_r.clone(), true),
        ("S7.2 unknown field", make_s_with_span(2, &unk_attr), base_f.clone(), base_r.clone(), true),
        ("S7.2.5 unknown anchor enum", make_s_with_span(2, &attr(5, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("S7.3 unknown field", make_s_with_span(3, &cat(&[&attr(1, 0, &q(&[10.])), &unk_attr])), base_f.clone(), base_r.clone(), true),
        ("S7.3.2 unknown adjust enum", make_s_with_span(3, &cat(&[&attr(1, 0, &q(&[10.])), &attr(2, 0, &[9])])), base_f.clone(), base_r.clone(), true),
        ("S7.4 unknown field", make_s_with_span(4, &cat(&[&attr(1, 0, &[0]), &unk_attr])), base_f.clone(), base_r.clone(), true),
        ("S7.4.1 unknown mode enum", make_s_with_span(4, &attr(1, 0, &[9])), base_f.clone(), base_r.clone(), true),
        ("S7.5 unknown field", make_s_with_span(5, &cat(&[&attr(1, 0, &seq(&[&cat(&[&u(1), &blob(b"r")])])), &unk_attr])), base_f.clone(), base_r.clone(), true),
        ("S7.5.2 unknown layout enum", make_s_with_span(5, &cat(&[&attr(1, 0, &seq(&[&cat(&[&u(1), &blob(b"r")])])), &attr(2, 0, &[9])])), base_f.clone(), base_r.clone(), true),
        ("F top-level unknown field", base_s.clone(), cat(&[&base_f, &unk_attr]), base_r.clone(), true),
        ("F1 unknown frame kind", base_s.clone(), attr(1, 0, &[9]), base_r.clone(), true),
        ("F4 unknown length unit", base_s.clone(), cat(&[&path_f, &attr(4, 0, &len_b(9, 1.))]), base_r.clone(), true),
        ("F6 unknown path flag", base_s.clone(), cat(&[&path_f, &attr(6, 0, &[8])]), base_r.clone(), true),
        ("F7 unknown path align", base_s.clone(), cat(&[&path_f, &attr(7, 0, &[9])]), base_r.clone(), true),
        ("F8 unknown block align", base_s.clone(), cat(&[&box_f, &attr(8, 0, &[9])]), base_r.clone(), true),
        ("F9 unknown box sizing", base_s.clone(), cat(&[&box_f, &attr(9, 0, &[9])]), base_r.clone(), true),
        ("F10 unknown operand kind", base_s.clone(), cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&[9, 0]]), &q(&[0.])])]))]), base_r.clone(), true),
        ("F10 unknown padding kind", base_s.clone(), cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&area_op]), &[9], &q(&[0.])])]))]), base_r.clone(), true),
        ("F11 unknown operand kind", base_s.clone(), cat(&[&area_f, &attr(11, 0, &seq(&[&cat(&[&[9], &q(&[0.])])]))]), base_r.clone(), true),
        ("F12 unknown fit mode", base_s.clone(), cat(&[&box_f, &attr(12, 0, &cat(&[&[9], &q(&[1., 1.])]))]), base_r.clone(), true),
        ("R required unknown field", base_s.clone(), base_f.clone(), cat(&[&base_r, &unk_attr]), true),
        ("R3 unknown D field", base_s.clone(), base_f.clone(), {
            let d = cat(&[&attr(1, 0, &seq(&[&blob(b"A")])), &unk_attr]);
            with_fields(&base_r, &[(3, 0, Some(&seq(&[&cat(&[&blob(&d), &[0, 0, 2]])])))])
        }, true),
        ("R3 unknown match reason", base_s.clone(), base_f.clone(), {
            let d = attr(1, 0, &seq(&[&blob(b"A")]));
            with_fields(&base_r, &[(3, 0, Some(&seq(&[&cat(&[&blob(&d), &[0, 0, 9]])])))])
        }, true),
        ("R5 unknown caret affinity", base_s.clone(), base_f.clone(), {
            let stop = cat(&[&u(0), &q(&[0., 16.]), &[9]]);
            let cl = cat(&[&u(0), &u(0), &u(2), &[0, 0, 0], &q(&[0., 16., 10., 0.]), &seq(&[&stop])]);
            with_fields(&base_r, &[(5, 0, Some(&seq(&[&cl])))])
        }, true),
        ("R ignorable flag-1 field", base_s.clone(), base_f.clone(), cat(&[&base_r, &attr(31, 1, b"ignorable-meta")]), false),
        ("R8 ignorable paint extension", base_s.clone(), base_f.clone(), {
            let p = rec(2, &cat(&[&attr(7, 12, &color_rec(0., 0., 0., 1.)), &attr(31, 1, b"ext")]), 0, 0);
            let draw = draw_op(0, &cat(&[&cov(&[(0, 0)]), &blob(&p)]));
            with_fields(&base_r, &[(8, 0, Some(&seq(&[&draw])))])
        }, false),
        ("R11 ignored hint bytes kept", base_s.clone(), base_f.clone(), {
            let bad_hint = cat(&[&[0u8; 32], &u(0), &[0], &[9, 0, 0]]);
            cat(&[&base_r, &attr(11, 1, &seq(&[&bad_hint]))])
        }, false),
    ];

    let img = test_img();
    let link_path = PathItem::new(ItemId(1), Arc::new(rect_path_geo(0., 0., 40., 20.)), Arc::new(Style::default()));
    let mut records: Vec<Record> = vec![Record::Path(link_path)];
    let mut slots: Vec<Slot> = Vec::new();
    type ExpectedWire = (usize, usize, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, bool);
    let mut expected_wire: Vec<ExpectedWire> = Vec::new();
    for (idx, (_, sb, fb, rb, expect_settled)) in variants.drain(..).enumerate() {
        let s_res = deflate_resource(&sb);
        let r_res = deflate_resource(&rb);
        let s_enc = s_res.encoded_if_ready().unwrap().bytes.to_vec();
        let r_enc = r_res.encoded_if_ready().unwrap().bytes.to_vec();
        let s_slot = slots.len();
        slots.push(Slot::TextStory(s_res));
        let r_slot = slots.len();
        slots.push(Slot::TextResult(r_res));
        let mut ti = TextItem::new(ItemId((idx + 2) as u64), s_slot, r_slot, fb.clone().into());
        ti.links = Box::from([ItemId(1)]);
        records.push(Record::Text(Box::new(ti)));
        expected_wire.push((s_slot, r_slot, sb, fb, rb, s_enc, r_enc, expect_settled));
    }

    let vec_obj = VectorObject::with_slots(VectorObject::from_records(records).chunks().to_vec(), Arc::from(slots))
        .with_captured_fallback(img, Affine64::default()).unwrap();
    let mut doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut editor = crate::Editor::new(doc);
    let (_layer, edit) = editor.document().create_vector_layer_edit("AllLevels", vec_obj, None, 0).unwrap();
    editor.perform(edit).unwrap();

    let saved1 = save_editor(&editor);
    let art1 = open_artwork(saved1);
    let mut ed1 = crate::Editor::new(crate::Document::from_artwork(art1).unwrap());
    let l1 = ed1.document().scene().order().iter().copied().find(|h| ed1.document().scene().vector_handle(*h).is_some()).unwrap();

    let check_vector = |obj: &VectorObject| {
        let texts: Vec<&TextItem> = obj.records().filter_map(|(_, r)| r.text()).collect();
        assert_eq!(texts.len(), expected_wire.len());
        for (ti, (s_slot, r_slot, sb, fb, rb, s_enc, r_enc, expect_settled)) in texts.iter().zip(&expected_wire) {
            assert_eq!(ti.state.is_settled(), *expect_settled, "settled mismatch on item {:?}", ti.id);
            if *expect_settled {
                assert!(matches!(ti.state, TextState::Settled { playback: Some(_) }));
            } else {
                assert!(matches!(ti.state, TextState::Editable { result: Some(_), .. }));
            }
            assert_eq!(ti.frame_bytes.as_ref(), fb.as_slice());
            let Slot::TextStory(sr) = &obj.slots()[*s_slot] else { panic!("expected story slot"); };
            let Slot::TextResult(rr) = &obj.slots()[*r_slot] else { panic!("expected result slot"); };
            assert_eq!(sr.as_ref(), sb.as_slice());
            assert_eq!(rr.as_ref(), rb.as_slice());
            let se = sr.encoded_if_ready().unwrap();
            let re = rr.encoded_if_ready().unwrap();
            assert_eq!(se.encoding, ResourceEncoding::Deflate);
            assert_eq!(re.encoding, ResourceEncoding::Deflate);
            assert_eq!(se.bytes.as_ref(), s_enc.as_slice());
            assert_eq!(re.bytes.as_ref(), r_enc.as_slice());
        }
    };
    check_vector(ed1.document().scene().vector_layer(l1).unwrap());

    let moved = ed1.document().scene().vector_layer(l1).unwrap().with_transform(Affine64([1., 0., 0., 1., 40., 25.])).unwrap();
    let move_edit = ed1.document().vector_object_edit(l1, moved).unwrap();
    ed1.perform(move_edit).unwrap();

    let (dup_edit, dup_handles) = ed1.document().duplicate_layers_edit(&[l1], &ed1.document().output().context).unwrap();
    ed1.perform(dup_edit).unwrap();
    assert_eq!(dup_handles.len(), 1);

    doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed2 = crate::Editor::new(doc);
    let (copy_edit, copied) = ed2.document().import_layers_edit(&ed1.document().snapshot(), &[l1], None, 0, [10, 20]).unwrap();
    ed2.perform(copy_edit).unwrap();
    assert_eq!(copied.len(), 1);

    let reopened1 = open_artwork(save_editor(&ed1));
    assert_eq!(reopened1.vectors.len(), 2);
    for (_, _, v) in reopened1.vectors.iter() { check_vector(v); }

    let reopened2 = open_artwork(save_editor(&ed2));
    assert_eq!(reopened2.vectors.len(), 1);
    check_vector(reopened2.vectors.iter().next().unwrap().2);
}

#[test]
fn done_means_2_and_5_nothing_drifts_golden_fixtures_and_absent_zero_default() {
    let mut d_min = FontDescriptor::new(vec!["A".into()]);
    assert_eq!(hex_of(&encode_font_descriptor(&d_min)), "2003010141");
    d_min.slant = Some(FontSlant::Upright);
    let d_upright = encode_font_descriptor(&d_min);
    d_min.slant = Some(FontSlant::Oblique(0.0));
    let d_oblique0 = encode_font_descriptor(&d_min);
    assert_eq!(hex_of(&d_upright), "2003010141e0010100");
    assert_eq!(hex_of(&d_oblique0), "2003010141e00109020000000000000000");
    assert_ne!(d_upright, d_oblique0);

    let d_full = FontDescriptor {
        families: Box::from(["A".into()]),
        subfamily: Some("B".into()),
        postscript: Some("C".into()),
        version: Some("1".into()),
        weight: Some(400.),
        width: Some(1.),
        slant: Some(FontSlant::Italic),
        face: Some(0),
        digest: Some([0xaa; 32]),
        catalog: Some("cat.1".into()),
    };
    let d_full_hex = "200301014140014260014380010131a001080000000000007940c00108000000000000f03fe001010180020100a00220aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaac002056361742e31";
    assert_eq!(hex_of(&encode_font_descriptor(&d_full)), d_full_hex);
    let mut st = CheckState::default();
    assert_eq!(decode_font_descriptor(&unhex(d_full_hex), &mut st).unwrap().unwrap(), d_full);

    let base_s = |c: CharStyle, p: ParagraphStyle, spans: Vec<Span>, writing: Option<WritingMode>, next_mark: Option<u64>| Story {
        text: "AB".into(),
        fonts: Box::from([FontDescriptor::new(vec!["A".into()])]),
        chars: Box::from([c]),
        paragraphs: Box::from([p]),
        runs: Box::from([(2, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: spans.into(),
        writing,
        next_mark,
    };

    let s_abs = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![], None, None));
    assert_eq!(hex_of(&s_abs), "20024142400701052003010141600501032001008001020100a00103010200c00103010000");

    let mut c_empty_paint = CharStyle::new(0);
    c_empty_paint.paint = Some(Arc::new(Style::default()));
    let mut c_black_paint = CharStyle::new(0);
    c_black_paint.paint = Some(Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])));
    let s_c3_empty = encode_story(&base_s(c_empty_paint, ParagraphStyle::default(), vec![], None, None));
    let s_c3_black = encode_story(&base_s(c_black_paint, ParagraphStyle::default(), vec![], None, None));
    assert_ne!(s_abs, s_c3_empty);
    assert_ne!(s_c3_empty, s_c3_black);
    assert_eq!(hex_of(&s_c3_empty), "200241424007010520030101416007010520010060008001020100a00103010200c00103010000");

    let mut c_c7 = CharStyle::new(0);
    c_c7.leading = Some(Length::px(19.2));
    let mut c_c16 = CharStyle::new(0);
    c_c16.features = Some(Box::from([(Tag4(*b"liga"), 0)]));
    let mut c_c17 = CharStyle::new(0);
    c_c17.axes = Some(Box::from([(Tag4(*b"wght"), 0.)]));
    let mut c_c20 = CharStyle::new(0);
    c_c20.emphasis = Some(Emphasis { kind: EmphasisKind::Dot, side: EmphasisSide::Auto });
    for b in [&encode_story(&base_s(c_c7, ParagraphStyle::default(), vec![], None, None)),
              &encode_story(&base_s(c_c16, ParagraphStyle::default(), vec![], None, None)),
              &encode_story(&base_s(c_c17, ParagraphStyle::default(), vec![], None, None)),
              &encode_story(&base_s(c_c20, ParagraphStyle::default(), vec![], None, None))] {
        assert_ne!(b, &s_abs);
    }

    let p_p11 = ParagraphStyle { mixed_sizes: Some(MixedSizeAlign::Baseline), ..Default::default() };
    let p_p12 = ParagraphStyle { upright_numbers: Some((0, false)), ..Default::default() };
    let p_p16_px0 = ParagraphStyle { gap_beside_latin: Some(Length::px(0.)), ..Default::default() };
    let p_p16_em0 = ParagraphStyle { gap_beside_latin: Some(Length::em(0.)), ..Default::default() };
    let b_p11 = encode_story(&base_s(CharStyle::new(0), p_p11, vec![], None, None));
    let b_p12 = encode_story(&base_s(CharStyle::new(0), p_p12, vec![], None, None));
    let b_p16_px0 = encode_story(&base_s(CharStyle::new(0), p_p16_px0, vec![], None, None));
    let b_p16_em0 = encode_story(&base_s(CharStyle::new(0), p_p16_em0, vec![], None, None));
    assert_eq!(hex_of(&b_p11), "20024142400701052003010141600501032001008001060104e0020100a00103010200c00103010000");
    assert_eq!(hex_of(&b_p12), "200241424007010520030101416005010320010080010701058003020000a00103010200c00103010000");
    assert_eq!(hex_of(&b_p16_px0), "200241424007010520030101416005010320010080010e010c800409000000000000000000a00103010200c00103010000");
    assert_ne!(b_p16_px0, b_p16_em0);
    assert_ne!(b_p16_px0, s_abs);

    let s_w0 = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![], Some(WritingMode::HorizontalTb), Some(1)));
    assert_eq!(hex_of(&s_w0), "20024142400701052003010141600501032001008001020100a00103010200c0010301000080020100a0020101");

    let span_pair = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Pair(PairSpan { seam: 1, kern: Some(Length::px(0.)) }) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_pair), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e0011401010000020e2001014009000000000000000000a0020102");

    let span_treat_adv0 = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Treatment(Box::new(TreatmentSpan { advance: Some(Length::px(0.)), opacity: Some(0.), ..Default::default() })) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_treat_adv0), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e0011d010101000117a00109000000000000000000c002080000000000000000a0020102");

    let span_pen_empty = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Pen(PenSpan::default()) },
    ], None, Some(2)));
    let span_pen_zero = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 1), body: SpanBody::Pen(PenSpan { x: Some(0.), y: Some(0.), dx: Some(Length::px(0.)), dy: Some(Length::px(0.)), anchor: Some(PenAnchor::Start) }) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_pen_empty), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e00106010102000100a0020102");
    assert_ne!(span_pen_empty, span_pen_zero);

    let span_fit = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Fit(FitSpan { length: 0., adjust: Some(FitAdjust::Stretch) }) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_fit), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e0011301010300020d20080000000000000000400101a0020102");

    let span_up = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Upright(UprightSpan { mode: UprightMode::Separate }) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_up), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e00109010104000203200101a0020102");

    let span_read_no_style = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Reading(ReadingSpan { pairs: Box::from([ReadingPair { base_len: 2, text: "".into() }]), layout: None, style: None, side: None, overhang: None }) },
    ], None, Some(2)));
    let span_read_style0 = encode_story(&base_s(CharStyle::new(0), ParagraphStyle::default(), vec![
        Span { mark: 1, range: TextRange::new(0, 2), body: SpanBody::Reading(ReadingSpan { pairs: Box::from([ReadingPair { base_len: 2, text: "".into() }]), layout: None, style: Some(0), side: None, overhang: None }) },
    ], None, Some(2)));
    assert_eq!(hex_of(&span_read_no_style), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e0010b0101050002052003010200a0020102");
    assert_eq!(hex_of(&span_read_style0), "20024142400701052003010141600501032001008001020100a00103010200c00103010000e0010e0101050002082003010200600100a0020102");
    assert_ne!(span_read_no_style, span_read_style0);

    assert_eq!(hex_of(&encode_frame(&Frame::point())), "200100");
    let mut f_path = Frame { kind: FrameKind::Path, curve: Some(Arc::new(line_path_geo(&[[0., 0.], [1., 0.]], false))), ..Frame::point() };
    let fp_abs = encode_frame(&f_path);
    f_path.start = Some(Length::px(0.));
    let fp_px0 = encode_frame(&f_path);
    f_path.start = Some(Length::fraction(0.));
    let fp_fr0 = encode_frame(&f_path);
    assert_eq!(hex_of(&fp_abs), "200102600a01020000000000800400");
    assert_eq!(hex_of(&fp_px0), "200102600a01020000000000800400800109000000000000000000");
    assert_eq!(hex_of(&fp_fr0), "200102600a01020000000000800400800109020000000000000000");
    assert_ne!(fp_abs, fp_px0);
    assert_ne!(fp_px0, fp_fr0);

    let spine = Arc::new(line_path_geo(&[[5., 0.], [5., 3.]], false));
    let drawn = Arc::new(rect_path_geo(0., 0., 10., 10.));
    let balloon_all = BalloonRecipe {
        next_key: 11,
        bodies: Box::from([
            BalloonBody { key: 1, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse },
            BalloonBody { key: 2, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::RoundedRect([2., 2., 2., 2.]) },
            BalloonBody { key: 3, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Burst { reps: 6, depth: 0.2, phase: 0. } },
            BalloonBody { key: 4, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Cloud { reps: 6, depth: 0.2, phase: 0. } },
            BalloonBody { key: 5, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Wavy { reps: 6, depth: 0.2, phase: 0. } },
            BalloonBody { key: 6, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Drawn { geometry: drawn, rule: FillRule::EvenOdd } },
        ]),
        tails: Box::from([
            BalloonTail { key: 7, body_key: 1, attach: 0.25, centerline: spine.clone(), base_width: 2., kind: BalloonTailKind::Pointed },
            BalloonTail { key: 8, body_key: 2, attach: 0.25, centerline: spine.clone(), base_width: 2., kind: BalloonTailKind::Round },
            BalloonTail { key: 9, body_key: 3, attach: 0.25, centerline: spine.clone(), base_width: 2., kind: BalloonTailKind::Bubbles { count: 3, last_fraction: 0.5 } },
            BalloonTail { key: 10, body_key: 4, attach: 0.25, centerline: spine, base_width: 2., kind: BalloonTailKind::Link { other_body: 5, other_attach: 0.75, other_width: 2. } },
        ]),
    };
    let b_enc = encode_balloon(&balloon_all, [0x12; 16]);
    assert_eq!(b_enc.len(), 674);
    assert_eq!(decode_balloon(&b_enc).unwrap(), (balloon_all, [0x12; 16]));

    let grad_rad = Gradient {
        kind: GradientKind::Radial { center0: [0., 0.], radius0: 0., center1: [0., 0.], radius1: 1. },
        box_mode: GradientBox::Absolute,
        spread: GradientSpread::Reflect,
        mix: GradientMix::Linear,
        transform: Affine64::default(),
        stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]),
    };
    let g_enc = encode_gradient(&grad_rad);
    assert_eq!(g_enc.len(), 153);
    assert_eq!(decode_gradient(&g_enc, 0b11111, CheckOutcome::Picture).unwrap(), grad_rad);

    let step_aff = StepOp::Affine(Affine64([1., 0., 0., 1., 2., 3.]));
    let sa_enc = encode_step_op(&step_aff);
    assert_eq!(hex_of(&sa_enc), "00000000000000f03f00000000000000000000000000000000000000000000f03f00000000000000400000000000000840");
    assert_eq!(decode_step_op(&sa_enc).unwrap(), step_aff);

    let r_abs_hints = min_result_bytes(2);
    let mut r_empty_hints = r_abs_hints.clone();
    r_empty_hints.extend(attr(11, 1, &[0]));
    assert_ne!(r_abs_hints, r_empty_hints);
    let mut rs = CheckState::default();
    let d_abs = decode_result(&r_abs_hints, &[], &[], None, None, &mut rs).unwrap().full.unwrap();
    let mut rs2 = CheckState::default();
    let d_emp = decode_result(&r_empty_hints, &[], &[], None, None, &mut rs2).unwrap().full.unwrap();
    assert_eq!(rs.resolve(), CheckOutcome::Fine);
    assert_eq!(rs2.resolve(), CheckOutcome::Fine);
    assert_eq!(d_abs, d_emp);
    assert_eq!(encode_result(&d_abs), r_abs_hints);
}

#[test]
fn all_13_drawings_independent_bytes_roundtrip() {
    let img = test_img();

    let verify_story_frame_result = |name: &str, sb: &[u8], fb: &[u8], rb: &[u8], media: &[usize], slots: &[Slot], links: usize| {
        let mut st = CheckState::default();
        let story = decode_story(sb, media.len(), &mut st).unwrap_or_else(|e| panic!("{name} S err: {e:?}")).unwrap_or_else(|| panic!("{name} S settled: {st:?}"));
        let frame = decode_frame(fb, links, &mut st).unwrap_or_else(|e| panic!("{name} F err: {e:?}")).unwrap_or_else(|| panic!("{name} F settled: {st:?}"));
        let res = decode_result(rb, media, slots, Some(&story), Some(&frame), &mut st).unwrap_or_else(|e| panic!("{name} R err: {e:?}"));
        assert_eq!(st.resolve(), CheckOutcome::Fine, "{name} state: {st:?}");
        let full = res.full.unwrap_or_else(|| panic!("{name} missing full result"));
        assert_eq!(encode_story(&story), sb, "{name} S roundtrip");
        assert_eq!(encode_frame(&frame), fb, "{name} F roundtrip");
        assert_eq!(encode_result(&full), rb, "{name} R roundtrip");
        let (mut st_m, mut st_w) = (CheckState::default(), CheckState::default());
        let dm = validate_result_in_memory(&full, &mut st_m).unwrap_or_else(|e| panic!("{name} mem err: {e:?}"));
        let dw = decode_result_independent(rb, &mut st_w).unwrap_or_else(|e| panic!("{name} wire err: {e:?}"));
        assert_eq!((st_m.resolve(), dm.full, dm.playback, dm.fit, dm.paint_max_media, dm.image_media_keys),
            (st_w.resolve(), dw.full, dw.playback, dw.fit, dw.paint_max_media, dw.image_media_keys), "{name} mem vs wire");
        if links == 0 {
            let imgs: Vec<Image> = media.iter().filter_map(|&si| match slots.get(si) { Some(Slot::Image(im)) => Some(im.clone()), _ => None }).collect();
            let (vo, tid) = VectorObject::default().with_text(&story, &frame, &full, &imgs, Affine64::default()).unwrap_or_else(|e| panic!("{name} with_text: {e}"));
            let vo = vo.replace_text(tid, &story, &frame, &full, &imgs, Affine64::default()).unwrap_or_else(|e| panic!("{name} replace_text: {e}"));
            let t_fast = vo.text_item(tid).unwrap();
            let raw_slots: Vec<Slot> = vo.slots().iter().map(|s| match s {
                Slot::TextStory(r) => Slot::TextStory(Resource::from(r.to_vec())),
                Slot::TextResult(r) => Slot::TextResult(Resource::from(r.to_vec())),
                other => other.clone(),
            }).collect();
            let mut stripped = t_fast.clone();
            stripped.state = TextState::Settled { playback: None };
            let vo_cold = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(stripped))]).chunks().to_vec(), Arc::from(raw_slots)).resolve_texts().unwrap();
            let t_cold = vo_cold.text_item(tid).unwrap();
            assert_eq!(t_fast.frame_bytes, t_cold.frame_bytes, "{name} frame_bytes");
            assert_eq!(t_fast.state, t_cold.state, "{name} TextState");
        }
        (story, frame, full)
    };

    let make_grad_paint = |box_mode: u8, m: &[f64; 6], c0: (f32, f32, f32), c1: (f32, f32, f32)| -> Vec<u8> {
        let stop0 = cat(&[&q(&[0.]), &color18(c0.0, c0.1, c0.2, 1.)]);
        let stop1 = cat(&[&q(&[1.]), &color18(c1.0, c1.1, c1.2, 1.)]);
        let v27 = cat(&[&[0], &q(&[0., 0., 1., 0.]), &[box_mode, 0, 0], &q(m), &seq(&[&stop0, &stop1])]);
        let k9 = rec(9, &attr(27, 0, &v27), 0, 0);
        rec(2, &attr(7, 12, &k9), 0, 0)
    };

    {
        let degs = [-9., 6., 12., -6., 8., -8., 5., 10.];
        let scales = [1.1, 0.9, 1.2, 1.1, 0.95, 1.15, 0.9, 1.2];
        let d0 = cat(&[&attr(1, 0, &seq(&[&blob(b"Display")])), &attr(4, 0, b"test-1"), &attr(8, 0, &u(0))]);
        let c3 = make_grad_paint(2, &[1., 0., 0., 1., 0., 0.], (1., 1., 0.), (1., 0., 0.));
        let c0 = cat(&[
            &attr(1, 0, &u(0)), &attr(2, 0, &q(&[80.])), &attr(3, 0, &c3), &attr(4, 0, b"en"),
            &attr(7, 0, &len_b(0, 80.)), &attr(19, 0, &[1]),
        ]);
        let mut marks = Vec::new();
        for i in 0..8usize {
            let mut body = attr(3, 0, &q(&[scales[i], scales[i], 0., degs[i] * std::f64::consts::PI / 180.]));
            if i == 2 {
                body.extend(attr(4, 0, &cat(&[&len_b(1, 0.3), &len_b(1, 0.)])));
                body.extend(attr(7, 0, &z(-1)));
            }
            marks.push(cat(&[&u((i + 1) as u64), &[1], &u(i as u64), &u(1), &blob(&body)]));
        }
        let mrefs: Vec<&[u8]> = marks.iter().map(Vec::as_slice).collect();
        let s_a = cat(&[
            &attr(1, 0, b"KRAKOOM!"), &attr(2, 0, &seq(&[&blob(&d0)])), &attr(3, 0, &seq(&[&blob(&c0)])),
            &attr(4, 0, &seq(&[&blob(b"")])), &attr(5, 0, &seq(&[&cat(&[&u(8), &u(0)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])), &attr(7, 0, &seq(&mrefs)), &attr(9, 0, &u(9)),
        ]);
        let f_a = attr(1, 0, &[0]);
        let mut r_a = min_result_bytes(8);
        let grad_r8 = make_grad_paint(4, &[320., 0., 0., 80., 0., -64.], (1., 1., 0.), (1., 0., 0.));
        let draw_a = draw_op(0, &cat(&[&cov(&[(0, 0)]), &blob(&grad_r8)]));
        r_a = with_fields(&r_a, &[(8, 0, Some(&seq(&[&draw_a])))]);
        let _ = verify_story_frame_result("(a) KRAKOOM!", &s_a, &f_a, &r_a, &[], &[], 0);
        let bend = StepOp::Bend { style: 1, vertical: false, bend: 0.2, hd: 0., vd: 0., rect: [0., -64., 320., 80.] };
        let persp = StepOp::Perspective { rect: [-40., -150., 400., 260.], corners: [[-20., -130.], [360., -150.], [330., 110.], [0., 100.]] };
        let mut t1 = TextItem::new(ItemId(1), 0, 1, f_a.into());
        t1.steps = Some(Arc::new(StepList::new(vec![
            StepEntry::Map { op: Arc::new(bend), unknown: None },
            StepEntry::Paint(PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 8.))),
            StepEntry::Contents { unknown: None },
            StepEntry::Map { op: Arc::new(persp), unknown: None },
        ])));
        let vo = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t1))]).chunks().to_vec(), Arc::from([Slot::TextStory(Resource::from(s_a)), Slot::TextResult(Resource::from(r_a))]))
            .with_captured_fallback(img.clone(), Affine64::default()).unwrap();
        let doc = crate::Document::new(PortableId::random(), 500, 400, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
        let mut ed = crate::Editor::new(doc);
        let (_, e) = ed.document().create_vector_layer_edit("(a)", vo, None, 0).unwrap();
        ed.perform(e).unwrap();
        let reopened = open_artwork(save_editor(&ed));
        assert!(!reopened.vectors.iter().next().unwrap().2.records().next().unwrap().1.text().unwrap().state.is_settled());
    }

    {
        for p17 in [0u8, 1u8] {
            let ko = "오늘 만나자";
            let d0 = attr(1, 0, &seq(&[&blob(b"Hangul")]));
            let c0 = cat(&[&attr(1, 0, &u(0)), &attr(2, 0, &q(&[20.])), &attr(4, 0, b"ko"), &attr(7, 0, &len_b(0, 20.))]);
            let p0 = attr(17, 0, &[p17]);
            let s_b = cat(&[
                &attr(1, 0, ko.as_bytes()), &attr(2, 0, &seq(&[&blob(&d0)])), &attr(3, 0, &seq(&[&blob(&c0)])),
                &attr(4, 0, &seq(&[&blob(&p0)])), &attr(5, 0, &seq(&[&cat(&[&u(ko.len() as u64), &u(0)])])),
                &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
            ]);
            let f_b = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[70., 40.]))]);
            let split = if p17 == 0 { 7u64 } else { 10u64 };
            let r4_0 = cat(&[&u(0), &u(split), &[0], &q(&[0., 16., 1., 0., 16., 4.]), &u(0), &u(0)]);
            let r4_1 = cat(&[&u(split), &u(ko.len() as u64 - split), &[0], &q(&[0., 36., 1., 0., 16., 4.]), &u(1), &u(0)]);
            let r5_0 = cat(&[&u(0), &u(0), &u(split), &[0, 0, 0], &q(&[0., 16., 30., 0.]), &seq(&[])]);
            let r5_1 = cat(&[&u(1), &u(split), &u(ko.len() as u64 - split), &[0, 0, 0], &q(&[0., 36., 30., 0.]), &seq(&[])]);
            let r_b = with_fields(&min_result_bytes(ko.len() as u64), &[(4, 0, Some(&seq(&[&r4_0, &r4_1]))), (5, 0, Some(&seq(&[&r5_0, &r5_1])))]);
            verify_story_frame_result("(b) Korean wrap", &s_b, &f_b, &r_b, &[], &[], 0);
        }
        let j = Affine64([1., 0., 0., 1., -80., -180.]);
        let hf = Affine64([-2., 0., 0., 1., 1160., -180.]);
        let w = hf.compose(j.inverse().unwrap());
        assert_eq!(w, Affine64([-2., 0., 0., 1., 1000., 0.]));
    }

    {
        let s_c = cat(&[
            &attr(1, 0, b"WAIT! WHAT?"),
            &attr(2, 0, &seq(&[&blob(&attr(1, 0, &seq(&[&blob(b"Display")])))])),
            &attr(3, 0, &seq(&[&blob(&cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"en")]))])),
            &attr(4, 0, &seq(&[&blob(&attr(1, 0, &[2]))])),
            &attr(5, 0, &seq(&[&cat(&[&u(11), &u(0)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
        ]);
        let f_c = cat(&[
            &attr(1, 0, &[3]), &attr(8, 0, &[1]),
            &attr(10, 0, &seq(&[&cat(&[&seq(&[&cat(&[&[1], &u(0), &u(1)])]), &[1], &q(&[12.])])])),
            &attr(12, 0, &cat(&[&[1], &q(&[1., 2.])])),
        ]);
        let f0 = cat(&[&u(0), &u(6), &[0], &q(&[20., 66., 1., 0., 16., 4.]), &u(0), &u(0)]);
        let f1 = cat(&[&u(6), &u(5), &[0], &q(&[158., 66., 1., 0., 16., 4.]), &u(0), &u(0)]);
        let c0 = cat(&[&u(0), &u(0), &u(6), &[0, 0, 0], &q(&[20., 66., 60., 0.]), &seq(&[])]);
        let c1 = cat(&[&u(1), &u(6), &u(5), &[0, 0, 0], &q(&[158., 66., 50., 0.]), &seq(&[])]);
        let r_c = with_fields(&min_result_bytes(11), &[(4, 0, Some(&seq(&[&f0, &f1]))), (5, 0, Some(&seq(&[&c0, &c1]))), (10, 0, Some(&q(&[1.25])))]);
        verify_story_frame_result("(c) split row balloon", &s_c, &f_c, &r_c, &[], &[], 1);
    }

    {
        let txt = "直骨門\n直骨門";
        let d_sc = attr(1, 0, &seq(&[&blob(b"SC")]));
        let d_tc = attr(1, 0, &seq(&[&blob(b"TC")]));
        let c_sc = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"zh-hans-cn")]);
        let c_tc = cat(&[&attr(1, 0, &u(1)), &attr(4, 0, b"zh-hant-tw")]);
        let pairs = seq(&[&cat(&[&u(3), &blob("ㄓˊ".as_bytes())]), &cat(&[&u(3), &blob("ㄍㄨˇ".as_bytes())]), &cat(&[&u(3), &blob("ㄇㄣˊ".as_bytes())])]);
        let sp = cat(&[&u(1), &[5], &u(10), &u(9), &blob(&cat(&[&attr(1, 0, &pairs), &attr(2, 0, &[2])]))]);
        let s_d = cat(&[
            &attr(1, 0, txt.as_bytes()), &attr(2, 0, &seq(&[&blob(&d_sc), &blob(&d_tc)])),
            &attr(3, 0, &seq(&[&blob(&c_sc), &blob(&c_tc)])), &attr(4, 0, &seq(&[&blob(b"")])),
            &attr(5, 0, &seq(&[&cat(&[&u(10), &u(0)]), &cat(&[&u(9), &u(1)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)]), &cat(&[&u(0), &u(1)])])),
            &attr(7, 0, &seq(&[&sp])), &attr(9, 0, &u(2)),
        ]);
        let reg0 = cat(&[&seq(&[&cat(&[&[1], &u(0), &u(1)])]), &[1], &q(&[4.])]);
        let reg1 = cat(&[&seq(&[&cat(&[&[1], &u(0), &u(2)])]), &[1], &q(&[4.])]);
        let f_d = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg0, &reg1]))]);
        let rf0 = cat(&[&u(0), &u(10), &[0], &q(&[4., 20., 1., 0., 16., 4.]), &u(0), &u(0)]);
        let rf1 = cat(&[&u(10), &u(9), &[0], &q(&[164., 20., 1., 0., 16., 4.]), &u(1), &u(1)]);
        let rf_aux = cat(&[&u(10), &u(3), &[1], &u(1), &u(0), &u("ㄓˊ".len() as u64), &q(&[184., 20., 1., 0., 6., 2.]), &u(1), &u(1)]);
        let cl_base = cat(&[&u(0), &u(0), &u(10), &[0, 0, 0], &q(&[4., 20., 60., 0.]), &seq(&[])]);
        let cl_aux = cat(&[&u(2), &u(10), &u(3), &[1], &u(1), &u(0), &u("ㄓˊ".len() as u64), &[0, 0], &q(&[184., 20., 10., 0.]), &seq(&[])]);
        let r_d = with_fields(&min_result_bytes(txt.len() as u64), &[(4, 0, Some(&seq(&[&rf0, &rf1, &rf_aux]))), (5, 0, Some(&seq(&[&cl_base, &cl_aux])))]);
        verify_story_frame_result("(d) two linked Chinese bodies", &s_d, &f_d, &r_d, &[], &[], 1);
    }

    {
        let txt = "山川東京24!?\n日本、。";
        let d0 = attr(1, 0, &seq(&[&blob(b"JP")]));
        let c0 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"ja"), &attr(7, 0, &len_b(0, 40.)), &attr(14, 0, &[1]), &attr(20, 0, &[0, 0]), &attr(22, 0, &[2])]);
        let c1 = cat(&[&attr(1, 0, &u(0)), &attr(2, 0, &q(&[6.])), &attr(4, 0, b"ja"), &attr(7, 0, &len_b(0, 6.))]);
        let p0 = cat(&[&attr(12, 0, &cat(&[&u(2), &[1]])), &attr(13, 0, &[1]), &attr(14, 0, &[1]), &attr(15, 0, &[2])]);
        let p1 = cat(&[&attr(6, 0, &len_b(0, 2.)), &p0]);
        let sp1 = cat(&[&u(1), &[5], &u(0), &u(6), &blob(&cat(&[&attr(1, 0, &seq(&[&cat(&[&u(3), &blob("やま".as_bytes())]), &cat(&[&u(3), &blob("かわ".as_bytes())])])), &attr(2, 0, &[0])]))]);
        let sp2 = cat(&[&u(2), &[5], &u(6), &u(6), &blob(&cat(&[&attr(1, 0, &seq(&[&cat(&[&u(3), &blob("とう".as_bytes())]), &cat(&[&u(3), &blob("きょう".as_bytes())])])), &attr(2, 0, &[1]), &attr(3, 0, &u(1)), &attr(5, 0, &[1])]))]);
        let sp3 = cat(&[&u(3), &[4], &u(12), &u(2), &blob(&attr(1, 0, &[0]))]);
        let s_e = cat(&[
            &attr(1, 0, txt.as_bytes()), &attr(2, 0, &seq(&[&blob(&d0)])),
            &attr(3, 0, &seq(&[&blob(&c0), &blob(&c1)])), &attr(4, 0, &seq(&[&blob(&p0), &blob(&p1)])),
            &attr(5, 0, &seq(&[&cat(&[&u(txt.len() as u64), &u(0)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)]), &cat(&[&u(1), &u(0)])])),
            &attr(7, 0, &seq(&[&sp1, &sp2, &sp3])), &attr(8, 0, &[1]), &attr(9, 0, &u(4)),
        ]);
        let f_e = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&cat(&[&[1], &u(0), &u(1)])]), &[1], &q(&[4.])])]))]);
        let rf = |a: u64, l: u64, x: f64, row: u64| cat(&[&u(a), &u(l), &[0], &q(&[x, 4., 0., 1., 10., 10.]), &u(row), &u(0)]);
        let r_e = with_fields(&min_result_bytes(txt.len() as u64), &[(4, 0, Some(&seq(&[&rf(0, 9, 134., 0), &rf(9, 8, 94., 1), &rf(17, 12, 54., 2)]))), (5, 0, Some(&seq(&[&cat(&[&u(0), &u(0), &u(3), &[0, 0, 0], &q(&[134., 4., 0., 20.]), &seq(&[])])])))]);
        verify_story_frame_result("(e) three Japanese columns", &s_e, &f_e, &r_e, &[], &[], 1);
    }

    {
        let txt = "سلام (123) hello";
        let d_ar = attr(1, 0, &seq(&[&blob(b"Arabic")]));
        let d_la = attr(1, 0, &seq(&[&blob(b"Latin")]));
        let c0 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"ar"), &attr(5, 0, &len_b(0, 2.))]);
        let c1 = cat(&[&attr(1, 0, &u(0)), &attr(3, 0, &fill_color(1., 0., 0., 1.)), &attr(4, 0, b"ar")]);
        let c2 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"ar")]);
        let c3 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"fa"), &attr(21, 0, &[3])]);
        let c4 = cat(&[&attr(1, 0, &u(1)), &attr(4, 0, b"en")]);
        let p0 = cat(&[&attr(1, 0, &[5]), &attr(2, 0, &[5]), &attr(3, 0, &[2]), &attr(18, 0, &[0])]);
        let sp1 = cat(&[&u(1), &[1], &u(0), &u(8), &blob(&attr(8, 0, &cat(&[&stroke_color(0., 0., 0., 1., 512), &rec(6, b"", 0, 0)])))]);
        let sp2 = cat(&[&u(2), &[1], &u(2), &u(4), &blob(&attr(4, 0, &cat(&[&len_b(0, 0.), &len_b(0, -8.)])))]);
        let s_f = cat(&[
            &attr(1, 0, txt.as_bytes()), &attr(2, 0, &seq(&[&blob(&d_ar), &blob(&d_la)])),
            &attr(3, 0, &seq(&[&blob(&c0), &blob(&c1), &blob(&c2), &blob(&c3), &blob(&c4)])),
            &attr(4, 0, &seq(&[&blob(&p0)])),
            &attr(5, 0, &seq(&[&cat(&[&u(2), &u(0)]), &cat(&[&u(2), &u(1)]), &cat(&[&u(6), &u(2)]), &cat(&[&u(3), &u(3)]), &cat(&[&u(2), &u(2)]), &cat(&[&u(5), &u(4)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
            &attr(7, 0, &seq(&[&sp1, &sp2])), &attr(9, 0, &u(3)),
        ]);
        let f_f = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[190., 20.]))]);
        let dual_stop0 = cat(&[&u(10), &q(&[100., 16.]), &[0]]);
        let dual_stop1 = cat(&[&u(10), &q(&[70., 16.]), &[1]]);
        let cl_dig = cat(&[&u(0), &u(10), &u(3), &[0, 0, 2], &q(&[70., 16., 30., 0.]), &seq(&[&dual_stop0, &dual_stop1])]);
        let r_f = with_fields(&min_result_bytes(txt.len() as u64), &[(5, 0, Some(&seq(&[&cl_dig])))]);
        verify_story_frame_result("(f) Arabic joins + Persian digits", &s_f, &f_f, &r_f, &[], &[], 0);
    }

    {
        let txt = "A😀fi";
        let d0 = attr(1, 0, &seq(&[&blob(b"Latin")]));
        let d1 = attr(1, 0, &seq(&[&blob(b"Emoji")]));
        let c0 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"en")]);
        let c1 = cat(&[&attr(1, 0, &u(1)), &attr(4, 0, b"en")]);
        let rad = |d: f64| d * std::f64::consts::PI / 180.;
        let m1 = cat(&[&u(1), &[1], &u(0), &u(7), &blob(&attr(10, 0, &q(&[0.5])))]);
        let m2 = cat(&[&u(2), &[2], &u(0), &u(1), &blob(&cat(&[&attr(1, 0, &q(&[10.])), &attr(2, 0, &q(&[60.]))]))]);
        let m3 = cat(&[&u(3), &[1], &u(1), &u(6), &blob(&cat(&[&attr(8, 0, &cat(&[&stroke_color(0., 0., 0., 1., 512), &rec(6, b"", 0, 0)])), &attr(10, 0, &q(&[0.6]))]))]);
        let m4 = cat(&[&u(4), &[1], &u(1), &u(4), &blob(&attr(3, 0, &q(&[1., 1., 0., rad(5.)])))]);
        let m5 = cat(&[&u(5), &[2], &u(1), &u(4), &blob(&attr(1, 0, &q(&[40.])))]);
        let m6 = cat(&[&u(6), &[1], &u(5), &u(2), &blob(&cat(&[&attr(1, 0, &[1]), &attr(3, 0, &q(&[1., 1., 0., rad(15.)]))]))]);
        let m7 = cat(&[&u(7), &[2], &u(5), &u(1), &blob(&attr(3, 0, &len_b(0, 3.)))]);
        let s_g = cat(&[
            &attr(1, 0, txt.as_bytes()), &attr(2, 0, &seq(&[&blob(&d0), &blob(&d1)])),
            &attr(3, 0, &seq(&[&blob(&c0), &blob(&c1)])), &attr(4, 0, &seq(&[&blob(b"")])),
            &attr(5, 0, &seq(&[&cat(&[&u(1), &u(0)]), &cat(&[&u(4), &u(1)]), &cat(&[&u(2), &u(0)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
            &attr(7, 0, &seq(&[&m1, &m2, &m3, &m4, &m5, &m6, &m7])), &attr(9, 0, &u(8)),
        ]);
        let f_g = attr(1, 0, &[0]);
        let sh_a = draw_op(0, &cat(&[&cov(&[(0, 0)]), &blob(&fill_color(0., 0., 0., 1.))]));
        let sh_stroke = draw_op(0, &cat(&[&cov(&[(1, 4), (0, 1)]), &blob(&stroke_color(0., 0., 0., 1., 512))]));
        let im_emoji = draw_op(1, &cat(&[&u(0), &q(&[1., 0., 0., 1., 40., 44.]), &[1, 0, 0]]));
        let sh_fi = draw_op(0, &cat(&[&cov(&[(0, 1)]), &blob(&fill_color(0., 0., 0., 1.))]));
        let inner = draw_op(2, &cat(&[&q(&[0.6]), &seq(&[&sh_stroke, &im_emoji, &sh_fi])]));
        let outer = draw_op(2, &cat(&[&q(&[0.5]), &seq(&[&sh_a, &inner])]));
        let inst = cat(&[&u(0), &[0, 0], &q(&[1., 0., 0., 1., 0., 0.])]);
        let r_g = with_fields(&min_result_bytes(7), &[
            (7, 0, Some(&seq(&[&inst, &inst]))),
            (8, 0, Some(&seq(&[&outer]))),
            (9, 0, Some(&cov(&[(0, 0), (1, 4), (0, 1)]))),
        ]);
        let slots = vec![Slot::TextStory(Resource::from(s_g.clone())), Slot::TextResult(Resource::from(r_g.clone())), Slot::Image(img.clone())];
        verify_story_frame_result("(g) SVG pen + color emoji stroke", &s_g, &f_g, &r_g, &[2], &slots, 0);
    }

    {
        let c3 = make_grad_paint(3, &[1., 0., 0., 1., 0., 0.], (0., 0., 1.), (1., 0., 0.));
        let s_h = cat(&[
            &attr(1, 0, b"ABCD"),
            &attr(2, 0, &seq(&[&blob(&attr(1, 0, &seq(&[&blob(b"Latin")])))])),
            &attr(3, 0, &seq(&[&blob(&cat(&[&attr(1, 0, &u(0)), &attr(3, 0, &c3), &attr(4, 0, b"en")]))])),
            &attr(4, 0, &seq(&[&blob(&attr(1, 0, &[0]))])),
            &attr(5, 0, &seq(&[&cat(&[&u(4), &u(0)])])),
            &attr(6, 0, &seq(&[&cat(&[&u(0), &u(0)])])),
            &attr(7, 0, &seq(&[&cat(&[&u(1), &[3], &u(0), &u(4), &blob(&cat(&[&attr(1, 0, &q(&[120.])), &attr(2, 0, &[1])]))])])),
            &attr(9, 0, &u(2)),
        ]);
        let curve = vector_records::encode_geometry(&line_path_geo(&[[0., 80.], [400., 80.]], false));
        let f_h = cat(&[&attr(1, 0, &[2]), &attr(3, 0, &curve), &attr(4, 0, &len_b(2, 0.25)), &attr(6, 0, &[1])]);
        let r_h = with_fields(&min_result_bytes(4), &[(4, 0, Some(&seq(&[&cat(&[&u(0), &u(4), &[0], &q(&[300., 80., -1., 0., 16., 4.]), &u(0), &u(0)])])))]);
        verify_story_frame_result("(h) reversed textPath", &s_h, &f_h, &r_h, &[], &[], 0);

        let heb = "אבג";
        let s_he = with_fields(&s_h, &[
            (1, 0, Some(heb.as_bytes())),
            (4, 0, Some(&seq(&[&blob(&cat(&[&attr(1, 0, &[0]), &attr(3, 0, &[2])]))]))),
            (5, 0, Some(&seq(&[&cat(&[&u(heb.len() as u64), &u(0)])]))),
            (7, 0, Some(&seq(&[&cat(&[&u(1), &[3], &u(0), &u(heb.len() as u64), &blob(&cat(&[&attr(1, 0, &q(&[60.])), &attr(2, 0, &[1])]))])]))),
        ]);
        let f_he = cat(&[&attr(1, 0, &[2]), &attr(3, 0, &curve), &attr(4, 0, &len_b(0, 0.)), &attr(5, 0, &len_b(2, 0.25)), &attr(6, 0, &[1])]);
        verify_story_frame_result("(h) RTL Hebrew textPath", &s_he, &f_he, &min_result_bytes(heb.len() as u64), &[], &[], 0);
    }

    {
        let s_i = min_story_bytes("ONE TWO THREE");
        let f_i = cat(&[
            &attr(1, 0, &[3]),
            &attr(10, 0, &seq(&[
                &cat(&[&seq(&[&cat(&[&[1], &u(0), &u(0)])]), &[1], &q(&[8.])]),
                &cat(&[&seq(&[&cat(&[&[1], &u(1), &u(0)])]), &[1], &q(&[8.])]),
            ])),
            &attr(11, 0, &seq(&[&cat(&[&[1], &u(2), &u(0), &q(&[2.])])])),
        ]);
        verify_story_frame_result("(i) Inkscape flow", &s_i, &f_i, &min_result_bytes(13), &[], &[], 3);
        let mut controls = Vec::with_capacity(16);
        for j in 0..4 {
            for i in 0..4 {
                let y = if j == 0 && (i == 1 || i == 2) { -20. } else { (60 * j) as f64 };
                controls.push([160. * (i as f64) / 3., y]);
            }
        }
        let grid = StepOp::Grid { rect: [0., 0., 160., 180.], u: Box::from([0., 1.]), v: Box::from([0., 1.]), controls: controls.into() };
        let enc_g = encode_step_op(&grid);
        assert_eq!(decode_step_op(&enc_g).unwrap(), grid);
    }

    {
        let mn = "ᠮᠣᠩᠭᠣᠯ";
        let s_mn = with_fields(&min_story_bytes(mn), &[(8, 0, Some(&[2]))]);
        let f_mn = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[20., 120.]))]);
        let r_mn = with_fields(&min_result_bytes(mn.len() as u64), &[(4, 0, Some(&seq(&[&cat(&[&u(0), &u(mn.len() as u64), &[0], &q(&[10., 0., 0., 1., 10., 10.]), &u(0), &u(0)])])))]);
        verify_story_frame_result("(j) Mongolian vertical-lr", &s_mn, &f_mn, &r_mn, &[], &[], 0);

        let ur = "پاکستان";
        let c_ur = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"ur"), &attr(16, 0, &seq(&[&cat(&[b"curs", &u(1)])]))]);
        let s_ur = with_fields(&min_story_bytes(ur), &[
            (3, 0, Some(&seq(&[&blob(&c_ur)]))),
            (4, 0, Some(&seq(&[&blob(&attr(3, 0, &[2]))]))),
            (7, 0, Some(&seq(&[&cat(&[&u(1), &[3], &u(0), &u(ur.len() as u64), &blob(&cat(&[&attr(1, 0, &q(&[100.])), &attr(2, 0, &[1])]))])]))),
            (9, 0, Some(&u(2))),
        ]);
        let f_ur = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&cat(&[&[1], &u(0), &u(1)])]), &[1], &q(&[4.])])]))]);
        verify_story_frame_result("(j) Urdu Nastaliq", &s_ur, &f_ur, &min_result_bytes(ur.len() as u64), &[], &[], 1);
    }

    {
        let sfx = "ドーン!!";
        let c3 = cat(&[&stroke_color(1., 1., 1., 1., 1024), &stroke_color(0., 0., 0., 1., 512), &fill_color(1., 0., 0., 1.)]);
        let c0 = cat(&[&attr(1, 0, &u(0)), &attr(3, 0, &c3), &attr(4, 0, b"ja")]);
        let sp = cat(&[&u(1), &[1], &u(0), &u(sfx.len() as u64), &blob(&attr(8, 0, &cat(&[&stroke_color(0., 0., 0., 1., 2048), &rec(6, b"", 0, 0)])))]);
        let s_k = with_fields(&min_story_bytes(sfx), &[(3, 0, Some(&seq(&[&blob(&c0)]))), (7, 0, Some(&seq(&[&sp]))), (8, 0, Some(&[1])), (9, 0, Some(u(2).as_slice()))]);
        verify_story_frame_result("(k) own manga SFX", &s_k, &attr(1, 0, &[0]), &min_result_bytes(sfx.len() as u64), &[], &[], 0);
    }

    {
        let txt = "I ❤️ NY";
        let c0 = cat(&[
            &attr(1, 0, &u(0)), &attr(4, 0, b"ja"), &attr(9, 0, &q(&[1.1])), &attr(10, 0, &q(&[0.9])),
            &attr(13, 0, &[3]), &attr(14, 0, &[5]), &attr(20, 0, &[1, 1]),
        ]);
        let sp = cat(&[&u(1), &[1], &u(0), &u(txt.len() as u64), &blob(&attr(8, 0, &cat(&[&stroke_color(0., 0., 0., 1., 512), &rec(6, b"", 0, 0)])))]);
        let s_l = with_fields(&min_story_bytes(txt), &[(3, 0, Some(&seq(&[&blob(&c0)]))), (7, 0, Some(&seq(&[&sp]))), (8, 0, Some(&[1])), (9, 0, Some(&u(2)))]);
        let sh_border = draw_op(0, &cat(&[&cov(&[(1, 1), (0, 0)]), &blob(&stroke_color(0., 0., 0., 1., 512))]));
        let im_heart = draw_op(1, &cat(&[&u(0), &q(&[1., 0., 0., 1., 12., 0.]), &[1, 0, 0]]));
        let r_l = with_fields(&min_result_bytes(txt.len() as u64), &[(8, 0, Some(&seq(&[&sh_border, &im_heart]))), (9, 0, Some(&cov(&[(0, 0), (1, 1)])))]);
        let slots = vec![Slot::TextStory(Resource::from(s_l.clone())), Slot::TextResult(Resource::from(r_l.clone())), Slot::Image(img.clone())];
        verify_story_frame_result("(l) own bitmap emoji stroke + vertical JP", &s_l, &attr(1, 0, &[0]), &r_l, &[2], &slots, 0);
    }

    {
        let txt = "مرحبا Capy 2026!";
        let c0 = cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"ar"), &attr(21, 0, &[2])]);
        let p0 = cat(&[&attr(1, 0, &[5]), &attr(2, 0, &[2]), &attr(3, 0, &[2]), &attr(18, 0, &[0])]);
        let s_m = with_fields(&min_story_bytes(txt), &[(3, 0, Some(&seq(&[&blob(&c0)]))), (4, 0, Some(&seq(&[&blob(&p0)])))]);
        let f_m = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&cat(&[&[1], &u(0), &u(1)])]), &[1], &q(&[8.])])]))]);
        verify_story_frame_result("(m) own Arabic wavy balloon", &s_m, &f_m, &min_result_bytes(txt.len() as u64), &[], &[], 1);
        let wavy = BalloonRecipe {
            next_key: 3,
            bodies: Box::from([BalloonBody { key: 1, frame: [0., 0., 160., 80.], rotation: 0., pin: [80., 40.], scale: 1., kind: BalloonBodyKind::Wavy { reps: 10, depth: 0.15, phase: 0. } }]),
            tails: Box::from([BalloonTail { key: 2, body_key: 1, attach: 0.7, centerline: Arc::new(line_path_geo(&[[80., 80.], [100., 120.]], false)), base_width: 14., kind: BalloonTailKind::Bubbles { count: 3, last_fraction: 0.35 } }]),
        };
        assert_eq!(decode_balloon(&encode_balloon(&wavy, [0x77; 16])).unwrap(), (wavy, [0x77; 16]));
    }
}

#[test]
fn done_means_6_tightened_by_astras_last_check() {
    let check_s = |sb: &[u8]| -> CheckOutcome {
        let mut st = CheckState::default();
        match decode_story(sb, 0, &mut st) {
            Err(e) => e.outcome,
            Ok(_) => st.resolve(),
        }
    };

    let base_jp = min_story_bytes("山川");
    let read_span = |pairs: &[&[u8]], style: Option<u64>| {
        let mut body = attr(1, 0, &seq(pairs));
        if let Some(si) = style { body.extend(attr(3, 0, &u(si))); }
        let sp = cat(&[&u(1), &[5], &u(0), &u(6), &blob(&body)]);
        with_fields(&base_jp, &[(7, 0, Some(&seq(&[&sp]))), (9, 0, Some(&u(2)))])
    };
    assert_eq!(check_s(&read_span(&[&cat(&[&u(3), &blob(b"")]), &cat(&[&u(3), &blob("かわ".as_bytes())])], None)), CheckOutcome::Fine);
    assert_eq!(check_s(&read_span(&[&cat(&[&u(0), &blob(b"x")]), &cat(&[&u(6), &blob(b"y")])], None)), CheckOutcome::Settled);
    assert_eq!(check_s(&read_span(&[&cat(&[&u(2), &blob(b"x")]), &cat(&[&u(4), &blob(b"y")])], None)), CheckOutcome::Settled);
    assert_eq!(check_s(&read_span(&[&cat(&[&u(6), &blob(b"x")])], Some(0))), CheckOutcome::Fine);
    assert_eq!(check_s(&read_span(&[&cat(&[&u(6), &blob(b"x")])], Some(5))), CheckOutcome::Settled);
    let hb = min_story_bytes("A\nB");
    let sp_hb_read = cat(&[&u(1), &[5], &u(0), &u(3), &blob(&attr(1, 0, &seq(&[&cat(&[&u(3), &blob(b"r")])])))]);
    assert_eq!(check_s(&with_fields(&hb, &[(7, 0, Some(&seq(&[&sp_hb_read]))), (9, 0, Some(&u(2)))])), CheckOutcome::Settled);

    let s_read = read_span(&[&cat(&[&u(3), &blob("やま".as_bytes())]), &cat(&[&u(3), &blob("かわ".as_bytes())])], None);
    let mut st = CheckState::default();
    let story_read = decode_story(&s_read, 0, &mut st).unwrap().unwrap();
    let frame_pt = Frame::point();
    let r_aux_bad_off = with_fields(&min_result_bytes(6), &[(4, 0, Some(&seq(&[
        &cat(&[&u(0), &u(6), &[0], &q(&[0., 16., 1., 0., 16., 4.]), &u(0), &u(0)]),
        &cat(&[&u(0), &u(3), &[1], &u(1), &u(0), &u(99), &q(&[0., 4., 1., 0., 6., 2.]), &u(0), &u(0)]),
    ])))]);
    let mut st_r = CheckState::default();
    let _ = decode_result(&r_aux_bad_off, &[], &[], Some(&story_read), Some(&frame_pt), &mut st_r).unwrap();
    assert_eq!(st_r.resolve(), CheckOutcome::Settled);
    let r_aux_wrong_pair = with_fields(&min_result_bytes(6), &[(4, 0, Some(&seq(&[
        &cat(&[&u(0), &u(6), &[0], &q(&[0., 16., 1., 0., 16., 4.]), &u(0), &u(0)]),
        &cat(&[&u(0), &u(3), &[1], &u(1), &u(6), &u(6), &q(&[0., 4., 1., 0., 6., 2.]), &u(0), &u(0)]),
    ])))]);
    let mut st_r2 = CheckState::default();
    let _ = decode_result(&r_aux_wrong_pair, &[], &[], Some(&story_read), Some(&frame_pt), &mut st_r2).unwrap();
    assert_eq!(st_r2.resolve(), CheckOutcome::Settled);

    let base_ab = min_story_bytes("ABCD");
    let up_no_f1 = cat(&[&u(1), &[4], &u(0), &u(2), &blob(b"")]);
    assert_eq!(check_s(&with_fields(&base_ab, &[(7, 0, Some(&seq(&[&up_no_f1]))), (9, 0, Some(&u(2)))])), CheckOutcome::Settled);
    let up_ov1 = cat(&[&u(1), &[4], &u(0), &u(3), &blob(&attr(1, 0, &[0]))]);
    let up_ov2 = cat(&[&u(2), &[4], &u(1), &u(3), &blob(&attr(1, 0, &[0]))]);
    assert_eq!(check_s(&with_fields(&base_ab, &[(7, 0, Some(&seq(&[&up_ov1, &up_ov2]))), (9, 0, Some(&u(3)))])), CheckOutcome::Settled);
    let up_hb = cat(&[&u(1), &[4], &u(0), &u(3), &blob(&attr(1, 0, &[0]))]);
    assert_eq!(check_s(&with_fields(&hb, &[(7, 0, Some(&seq(&[&up_hb]))), (9, 0, Some(&u(2)))])), CheckOutcome::Settled);

    let p12_bad = with_fields(&base_ab, &[(4, 0, Some(&seq(&[&blob(&attr(12, 0, &cat(&[&u(5), &[0]])))])))]);
    assert_eq!(check_s(&p12_bad), CheckOutcome::Settled);
    let p16_neg = with_fields(&base_ab, &[(4, 0, Some(&seq(&[&blob(&attr(16, 0, &len_b(0, -1.)))])))]);
    assert_eq!(check_s(&p16_neg), CheckOutcome::Settled);

    let c4_cn = with_fields(&base_ab, &[(3, 0, Some(&seq(&[&blob(&cat(&[&attr(1, 0, &u(0)), &attr(4, 0, b"zH-Hant-CN")]))])))]);
    let mut st_c4 = CheckState::default();
    let dec_c4 = decode_story(&c4_cn, 0, &mut st_c4).unwrap().unwrap();
    assert_eq!(dec_c4.chars[0].language.as_deref(), Some("zh-hant-cn"));

    let tr_stroke_before_contents = cat(&[&u(1), &[1], &u(0), &u(4), &blob(&attr(8, 0, &cat(&[&stroke_color(0., 0., 0., 1., 512), &rec(6, b"", 0, 0)])))]);
    assert_eq!(check_s(&with_fields(&base_ab, &[(7, 0, Some(&seq(&[&tr_stroke_before_contents]))), (9, 0, Some(&u(2)))])), CheckOutcome::Fine);
    let tr_missing_contents = cat(&[&u(1), &[1], &u(0), &u(4), &blob(&attr(8, 0, &stroke_color(0., 0., 0., 1., 512)))]);
    assert_eq!(check_s(&with_fields(&base_ab, &[(7, 0, Some(&seq(&[&tr_missing_contents]))), (9, 0, Some(&u(2)))])), CheckOutcome::Settled);

    let dig = [0x33u8; 32];
    let d_with = cat(&[&attr(1, 0, &seq(&[&blob(b"A")])), &attr(8, 0, &u(0)), &attr(9, 0, &dig)]);
    let ax_ab = seq(&[&cat(&[b"wdth", &h(100.)]), &cat(&[b"wght", &h(700.)])]);
    let ax_ba = seq(&[&cat(&[b"wght", &h(700.)]), &cat(&[b"wdth", &h(100.)])]);
    let face_other = cat(&[&blob(&attr(1, 0, &seq(&[&blob(b"Other")]))), &[0, 0, 2]]);
    let face_target = cat(&[&blob(&d_with), &ax_ab, &[3, 4]]);
    let hint_target = cat(&[&dig, &u(0), &ax_ba, &[2, 1], &h(0.5), &seq(&[b"Hani"])]);
    let r_reordered = cat(&[&with_fields(&min_result_bytes(2), &[(3, 0, Some(&seq(&[&face_other, &face_target])))]), &attr(11, 1, &seq(&[&hint_target]))]);
    let mut st_h = CheckState::default();
    let dec_h = decode_result(&r_reordered, &[], &[], None, None, &mut st_h).unwrap().full.unwrap();
    assert_eq!(st_h.resolve(), CheckOutcome::Fine);
    assert_eq!(dec_h.hints.len(), 1);
    assert_eq!(dec_h.hints[0].digest, dig);
}

#[test]
fn done_means_3_truncation_and_seeded_mutation_sweep() {
    let valid_s = min_story_bytes("Hello 東京\nWorld!");
    let valid_f = cat(&[&attr(1, 0, &[1]), &attr(2, 0, &q(&[120., 40.])), &attr(12, 0, &cat(&[&[2], &q(&[0.5, 1.])]))]);
    let valid_r = min_result_bytes("Hello 東京\nWorld!".len() as u64);
    let valid_balloon = encode_balloon(&BalloonRecipe {
        next_key: 3,
        bodies: Box::from([BalloonBody { key: 1, frame: [0., 0., 10., 10.], rotation: 0., pin: [5., 5.], scale: 1., kind: BalloonBodyKind::Ellipse }]),
        tails: Box::from([BalloonTail { key: 2, body_key: 1, attach: 0.25, centerline: Arc::new(line_path_geo(&[[5., 10.], [5., 20.]], false)), base_width: 4., kind: BalloonTailKind::Pointed }]),
    }, [0x55; 16]);
    let valid_chunk = cat(&[
        &rec(8, &cat(&[&attr(17, 0, &q(&[1., 0., 0., 1., 5., 5.])), &attr(26, 0, &q(&[0.8]))]), 1, 4),
        &rec(5, &cat(&[&attr(15, 8, &u(0)), &attr(16, 8, &u(1)), &attr(18, 0, &valid_f)]), 2, 0),
        &[0],
    ]);

    for cut in 0..valid_s.len() {
        let mut st = CheckState::default();
        let res = decode_story(&valid_s[..cut], 0, &mut st);
        assert!(res.is_err() || st.resolve() >= CheckOutcome::Settled, "S cut {cut} unexpectedly valid");
    }
    for cut in 0..valid_f.len() {
        let mut st = CheckState::default();
        let res = decode_frame(&valid_f[..cut], 0, &mut st);
        if cut == 21 {
            assert!(res.unwrap().unwrap().fit.is_none());
        } else {
            assert!(res.is_err() || st.resolve() >= CheckOutcome::Settled, "F cut {cut} unexpectedly valid");
        }
    }
    for cut in 0..valid_r.len() {
        let mut st = CheckState::default();
        let res = decode_result(&valid_r[..cut], &[], &[], None, None, &mut st);
        assert!(res.is_err() || st.resolve() >= CheckOutcome::Settled, "R cut {cut} unexpectedly valid");
    }
    for cut in 0..valid_balloon.len() {
        assert!(decode_balloon(&valid_balloon[..cut]).is_none(), "balloon cut {cut} unexpectedly valid");
    }
    for cut in 0..valid_chunk.len() {
        assert!(vector_records::decode_chunk(&valid_chunk[..cut], 3, &mut Reading::slots(2)).is_err(), "chunk cut {cut} unexpectedly valid");
    }

    let mut st0 = CheckState::default();
    let story0 = decode_story(&valid_s, 0, &mut st0).unwrap().unwrap();
    let frame0 = decode_frame(&valid_f, 0, &mut st0).unwrap().unwrap();
    decode_result(&valid_r, &[], &[], Some(&story0), Some(&frame0), &mut st0).unwrap().full.unwrap();
    let t0 = TextItem::new(ItemId(1), 0, 1, valid_f.clone().into());
    let vo = VectorObject::with_slots(VectorObject::from_records(vec![Record::Text(Box::new(t0))]).chunks().to_vec(), Arc::from([Slot::TextStory(Resource::from(valid_s.clone())), Slot::TextResult(Resource::from(valid_r.clone()))]))
        .with_captured_fallback(test_img(), Affine64::default()).unwrap();
    let doc = crate::Document::new(PortableId::random(), 64, 64, crate::DocumentNames { paint: "p".into(), paper: "bg".into() });
    let mut ed = crate::Editor::new(doc);
    let (_, e) = ed.document().create_vector_layer_edit("Fuzz", vo, None, 0).unwrap();
    ed.perform(e).unwrap();
    let pkg = save_editor(&ed);
    let cancel = AtomicBool::new(false);
    for step in (0..pkg.len()).step_by((pkg.len() / 64).max(1)) {
        let b = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(&pkg[..step]))).unwrap();
        let opened = super::codec::open(b, Default::default(), &cancel);
        assert!(matches!(opened, Err(_) | Ok(super::codec::OpenOutcome::Failure { .. } | super::codec::OpenOutcome::RecoveredView { .. })));
    }

    let mut seed: u64 = 0x5eed_cafe_1b00_2026;
    let mut next_u64 = || -> u64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mutate = |orig: &[u8], rng: &mut dyn FnMut() -> u64| -> Vec<u8> {
        let mut buf = orig.to_vec();
        match rng() % 6 {
            0 if !buf.is_empty() => { let i = (rng() as usize) % buf.len(); buf[i] ^= 1 << (rng() % 8); }
            1 if buf.len() >= 2 => { let a = (rng() as usize) % buf.len(); let b = (rng() as usize) % buf.len(); buf.swap(a, b); }
            2 if !buf.is_empty() => { let i = (rng() as usize) % buf.len(); buf[i] = 0xff; }
            3 if buf.len() >= 4 => { let i = (rng() as usize) % (buf.len() - 3); buf[i..i + 4].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]); }
            4 if !buf.is_empty() => { let i = (rng() as usize) % buf.len(); let b = buf[i]; buf.insert(i, b); }
            5 if !buf.is_empty() => { let i = (rng() as usize) % buf.len(); buf.remove(i); }
            _ => {}
        }
        buf
    };
    for _ in 0..400 {
        let ms = mutate(&valid_s, &mut next_u64);
        let mut st = CheckState::default();
        let _ = decode_story(&ms, 0, &mut st);
        let mf = mutate(&valid_f, &mut next_u64);
        let mut st = CheckState::default();
        let _ = decode_frame(&mf, 0, &mut st);
        let mr = mutate(&valid_r, &mut next_u64);
        let mut st = CheckState::default();
        let _ = decode_result(&mr, &[], &[], None, None, &mut st);
        let mb = mutate(&valid_balloon, &mut next_u64);
        let _ = decode_balloon(&mb);
        let mc = mutate(&valid_chunk, &mut next_u64);
        let _ = vector_records::decode_chunk(&mc, 3, &mut Reading::slots(2));
    }
    for _ in 0..64 {
        let mp = mutate(&pkg, &mut next_u64);
        let b = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(mp))).unwrap();
        let _ = super::codec::open(b, Default::default(), &cancel);
    }
}

#[test]
fn in_memory_result_validation_matches_wire_decode_on_samples_and_refusals() {
    let assert_same = |label: &str, r: &TextResult| {
        let bytes = encode_result(r);
        let (mut st_m, mut st_w) = (CheckState::default(), CheckState::default());
        let rm = validate_result_in_memory(r, &mut st_m);
        let rw = decode_result_independent(&bytes, &mut st_w);
        match (rm, rw) {
            (Ok(dm), Ok(dw)) => {
                assert_eq!((st_m.resolve(), st_m.primary.map(|e| e.rule)), (st_w.resolve(), st_w.primary.map(|e| e.rule)), "{label} state");
                assert_eq!((dm.full, dm.playback, dm.fit, dm.paint_max_media, dm.image_media_keys),
                    (dw.full, dw.playback, dw.fit, dw.paint_max_media, dw.image_media_keys), "{label} decoded");
            }
            (Err(em), Err(ew)) => assert_eq!((em.outcome, em.rule), (ew.outcome, ew.rule), "{label} err"),
            (m, w) => panic!("{label} verdict mismatch: mem={m:?} (st={st_m:?}) vs wire={w:?} (st={st_w:?})"),
        }
    };

    let base_res = || -> TextResult {
        let mut st = CheckState::default();
        let mut r = (*decode_result_independent(&min_result_bytes(2), &mut st).unwrap().full.unwrap()).clone();
        r.faces = Box::from([ActualFace {
            descriptor: FontDescriptor { families: Box::from([Arc::from("Sans")]), digest: Some([0x22; 32]), ..FontDescriptor::default() },
            axes: Box::from([(Tag4(*b"wght"), 400.0), (Tag4(*b"wdth"), 100.0)]),
            synthesis: 0,
            reason: MatchReason::Exact,
        }]);
        r
    };

    let mut canon = base_res();
    canon.faces[0].descriptor.weight = Some(400.0);
    canon.faces[0].descriptor.slant = Some(FontSlant::Oblique(-0.0));
    canon.faces[0].axes = Box::from([(Tag4(*b"wght"), -0.0), (Tag4(*b"wdth"), 100.0)]);
    canon.fragments[0].origin = [-0.0, 16.0];
    canon.clusters[0].stops = Box::from([CaretStop { offset: 0, caret: [-0.0, 16.0], affinity: CaretAffinity::Downstream }]);
    Arc::make_mut(&mut canon.playback.outlines[0].contours)[0].start = [-0.0, 0.0];
    canon.playback.instances[0].transform = Affine64([1., -0.0, 0., 1., -0.0, 0.]);
    canon.playback.ink = Box::from([ResultDraw::Shape {
        coverage: Box::from([CoverageRef::Instance(0)]),
        paints: Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 1.0001))])),
    }]);
    canon.hints = Box::from([
        FaceHint { digest: [0x22; 32], face: 0, axes: Box::from([(Tag4(*b"wght"), -0.0), (Tag4(*b"wdth"), 100.0)]), class: FamilyClass::Sans, x_height: Some(0.5), scripts: Box::from([Tag4(*b"Zyyy"), Tag4(*b"Latn")]) },
        FaceHint { digest: [0x22; 32], face: 0, axes: Box::from([(Tag4(*b"wdth"), 100.0), (Tag4(*b"wght"), 0.0)]), class: FamilyClass::Serif, x_height: Some(0.6), scripts: Box::default() },
        FaceHint { digest: [0x99; 32], face: 0, axes: Box::default(), class: FamilyClass::Sans, x_height: Some(0.5), scripts: Box::default() },
    ]);
    canon.unknown_ignorable = Box::from([(30, Arc::from(&[1u8, 2][..])), (20, Arc::from(&[3u8][..]))]);
    assert_same("canonicalize-axes-hints-stroke-negzero-unknown", &canon);

    type ResultMutation = (&'static str, Box<dyn FnOnce(&mut TextResult)>);
    let cases: Vec<ResultMutation> = vec![
        ("r1-overflow", Box::new(|r| r.consumed = TextRange::new(u64::MAX, 1))),
        ("r2-empty-native", Box::new(|r| { r.playback.stamp.mode = ResultMode::Native; r.playback.stamp.composer = Arc::from(""); })),
        ("r3-empty-families", Box::new(|r| r.faces[0].descriptor.families = Box::default())),
        ("r3-empty-family-str", Box::new(|r| r.faces[0].descriptor.families = Box::from([Arc::from("")]))),
        ("r3-empty-subfamily", Box::new(|r| r.faces[0].descriptor.subfamily = Some(Arc::from("")))),
        ("r3-weight-range", Box::new(|r| r.faces[0].descriptor.weight = Some(0.5))),
        ("r3-weight-nan", Box::new(|r| r.faces[0].descriptor.weight = Some(f64::NAN))),
        ("r3-width-zero", Box::new(|r| r.faces[0].descriptor.width = Some(0.0))),
        ("r3-oblique-range", Box::new(|r| r.faces[0].descriptor.slant = Some(FontSlant::Oblique(2.0)))),
        ("r3-bad-catalog", Box::new(|r| r.faces[0].descriptor.catalog = Some(Arc::from("BAD CAT")))),
        ("r3-dup-axis", Box::new(|r| r.faces[0].axes = Box::from([(Tag4(*b"wght"), 400.0), (Tag4(*b"wght"), 700.0)]))),
        ("r3-invalid-tag4", Box::new(|r| r.faces[0].axes = Box::from([(Tag4([0, 0, 0, 0]), 1.0)]))),
        ("r3-nan-axis", Box::new(|r| r.faces[0].axes = Box::from([(Tag4(*b"wght"), f32::NAN)]))),
        ("r3-synth-mask", Box::new(|r| r.faces[0].synthesis = 4)),
        ("r4-neg-ascent", Box::new(|r| r.fragments[0].ascent = -1.0)),
        ("r4-nonunit-tangent", Box::new(|r| r.fragments[0].tangent = [2.0, 0.0])),
        ("r4-first-row-nonzero", Box::new(|r| r.fragments[0].row = 1)),
        ("r4-row-jump", Box::new(|r| { let mut f2 = r.fragments[0]; f2.row = 2; r.fragments = Box::from([r.fragments[0], f2]); })),
        ("r4-nan-origin", Box::new(|r| r.fragments[0].origin = [f64::NAN, 0.0])),
        ("r5-frag-oob", Box::new(|r| r.clusters[0].fragment = 5)),
        ("r5-frag-decrease", Box::new(|r| {
            let mut f2 = r.fragments[0]; f2.row = 1; r.fragments = Box::from([r.fragments[0], f2]);
            let mut c0 = r.clusters[0].clone(); c0.fragment = 1;
            let mut c1 = r.clusters[0].clone(); c1.fragment = 0;
            r.clusters = Box::from([c0, c1]);
        })),
        ("r5-face-oob", Box::new(|r| r.clusters[0].primary_face = Some(9))),
        ("r5-bidi-127", Box::new(|r| r.clusters[0].bidi_level = 127)),
        ("r5-nan-stop", Box::new(|r| r.clusters[0].stops = Box::from([CaretStop { offset: 0, caret: [f64::NAN, 0.], affinity: CaretAffinity::Downstream }]))),
        ("r6-empty-contours", Box::new(|r| r.playback.outlines[0].contours = Arc::default())),
        ("r6-empty-segments", Box::new(|r| Arc::make_mut(&mut r.playback.outlines[0].contours)[0].segments = Box::default())),
        ("r6-nan-point", Box::new(|r| Arc::make_mut(&mut r.playback.outlines[0].contours)[0].start = [f32::NAN, 0.0])),
        ("r7-outline-oob", Box::new(|r| r.playback.instances[0].outline = 9)),
        ("r7-glyph-face-oob", Box::new(|r| r.playback.instances[0].glyph = Some(GlyphProv { face: 9, gid: 1 }))),
        ("r7-glyph-gid-max", Box::new(|r| r.playback.instances[0].glyph = Some(GlyphProv { face: 0, gid: MAX_GLYPH_ID as u32 + 1 }))),
        ("r7-cluster-oob", Box::new(|r| r.playback.instances[0].cluster = Some(9))),
        ("r7-nan-matrix", Box::new(|r| r.playback.instances[0].transform = Affine64([f64::NAN, 0., 0., 1., 0., 0.]))),
        ("r8-inst-oob", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(9)]), paints: Arc::new(Style::new(vec![])) }]))),
        ("r8-img-oob", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Shape { coverage: Box::from([CoverageRef::Image(9)]), paints: Arc::new(Style::new(vec![])) }]))),
        ("r8-img-points-shape", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Shape { coverage: Box::from([CoverageRef::Image(0)]), paints: Arc::new(Style::new(vec![])) }]))),
        ("r8-bad-alpha", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(0)]), paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Color { color: RgbColor { space: crate::color::RgbSpace::Srgb, rgba: [0., 0., 0., 2.0], linear_rgb: None }, unknown: None }, unknown: None })])) }]))),
        ("r8-bad-grad-box", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Shape { coverage: Box::from([CoverageRef::Instance(0)]), paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::Gradient { gradient: Arc::new(Gradient { kind: GradientKind::Linear { start: [0., 0.], end: [1., 0.] }, box_mode: GradientBox::Run, spread: GradientSpread::Pad, mix: GradientMix::Srgb, transform: Affine64::default(), stops: Box::from([(0., RgbColor::BLACK), (1., RgbColor::WHITE)]) }), unknown: None }, unknown: None })])) }]))),
        ("r8-img-cluster-oob", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Image { media_key: 0, transform: Affine64::default(), sampling: ImageSampling::Linear, cluster: Some(9), glyph: None }]))),
        ("r8-img-face-oob", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Image { media_key: 0, transform: Affine64::default(), sampling: ImageSampling::Linear, cluster: None, glyph: Some(GlyphProv { face: 9, gid: 1 }) }]))),
        ("r8-group-opacity-hi", Box::new(|r| r.playback.ink = Box::from([ResultDraw::Group { opacity: 1.5, children: Box::default() }]))),
        ("r8-group-depth", Box::new(|r| {
            let mut d = ResultDraw::Group { opacity: 1.0, children: Box::default() };
            for _ in 0..=MAX_TEXT_DEPTH { d = ResultDraw::Group { opacity: 1.0, children: Box::from([d]) }; }
            r.playback.ink = Box::from([d]);
        })),
        ("r9-inst-oob", Box::new(|r| r.playback.silhouette = Box::from([CoverageRef::Instance(9)]))),
        ("r9-img-points-shape", Box::new(|r| r.playback.silhouette = Box::from([CoverageRef::Image(0)]))),
        ("r10-zero", Box::new(|r| r.fit = 0.0)),
        ("r10-nan", Box::new(|r| r.fit = f64::NAN)),
        ("unknown-num-le-11", Box::new(|r| r.unknown_ignorable = Box::from([(5, Arc::from(&[0u8][..]))]))),
        ("unknown-dup", Box::new(|r| r.unknown_ignorable = Box::from([(20, Arc::from(&[0u8][..])), (20, Arc::from(&[1u8][..]))]))),
    ];
    for (label, mutate) in cases {
        let mut r = base_res();
        mutate(&mut r);
        assert_same(label, &r);
    }

    let story = Story::plain("Hi", FontDescriptor::new(vec![Arc::from("Sans")]), CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let frame = Frame::box_frame(100., 40.);
    let good = base_res();
    let (vo, tid) = VectorObject::default().with_text(&story, &frame, &good, &[], Affine64::default()).unwrap();
    assert!(vo.replace_text(tid, &story, &frame, &TextResult { consumed: TextRange::new(0, 99), ..good.clone() }, &[], Affine64::default()).is_err());
    assert!(vo.replace_text(tid, &story, &frame, &TextResult { fit: 1.2, ..good.clone() }, &[], Affine64::default()).is_err());
    let mut bad_img = good.clone();
    bad_img.playback.ink = Box::from([ResultDraw::Image { media_key: 0, transform: Affine64::default(), sampling: ImageSampling::Linear, cluster: None, glyph: None }]);
    assert!(vo.replace_text(tid, &story, &frame, &bad_img, &[], Affine64::default()).is_err());
    assert!(vo.replace_text(tid, &story, &Frame::box_frame(-1., 20.), &good, &[], Affine64::default()).is_err());
    let mut bad_story = story.clone();
    bad_story.chars = Box::from([CharStyle { size: Some(-5.0), ..CharStyle::new(0) }]);
    assert!(vo.replace_text(tid, &bad_story, &frame, &good, &[], Affine64::default()).is_err());
}

#[test]
fn waiting_result_matches_only_the_exact_pending_form() {
    let story = Story::plain("A", FontDescriptor::new(vec![Arc::from("Sans")]), CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let frame = Frame::point();
    let build = |r2_bytes: &str| {
        let mut bytes = unhex("20 02 00 01");
        bytes.extend(unhex(r2_bytes));
        bytes.extend(unhex("60 01 00 80 01 01 00 a0 01 01 00 c0 01 01 00 e0 01 01 00 80 02 01 00 a0 02 01 00"));
        bytes.extend(attr(10, 0, &q(&[1.0])));
        bytes
    };
    let decode = |bytes: &[u8]| {
        let mut st = CheckState::default();
        let decoded = decode_result_independent(bytes, &mut st).expect("valid result");
        assert_eq!(st.resolve(), CheckOutcome::Fine);
        (*decoded.full.expect("full result")).clone()
    };

    let beta_pending = decode(&build("40 05 02 00 00 00 00"));
    assert!(beta_pending.waits(), "beta pending bytes wait");
    let (vo, _) = VectorObject::default().with_text(&story, &frame, &beta_pending, &[], Affine64::default()).unwrap();
    assert!(vo.has_unset_texts() && vo.unset_texts().len() == 1);

    let mut provisional = beta_pending.clone();
    provisional.fragments = Box::from([ResultFragment {
        source: ResultRef { base: TextRange::new(0, 1), aux: None },
        origin: [0.0, 16.0], tangent: [1.0, 0.0], ascent: 12.0, descent: 4.0, row: 0, region: 0,
    }]);
    provisional.clusters = Box::from([ResultCluster {
        fragment: 0, source: ResultRef { base: TextRange::new(0, 1), aux: None }, primary_face: None, bidi_level: 0,
        origin: [0.0, 16.0], advance: [10.0, 0.0], stops: Box::default(),
    }]);
    provisional.fit = 0.75;
    assert!(decode(&encode_result(&provisional)).waits(), "provisional fragments, clusters and fit stay waiting");

    let stamped_blank = decode(&build("40 0f 02 0a 66 69 6e 69 73 68 65 64 2f 31 00 00 00"));
    assert!(!stamped_blank.waits(), "stamped blank does not wait");
    let (vo, _) = VectorObject::default().with_text(&story, &frame, &stamped_blank, &[], Affine64::default()).unwrap();
    assert!(!vo.has_unset_texts() && vo.unset_texts().is_empty());

    let mut sil_only = beta_pending.clone();
    sil_only.playback.outlines = Box::from([TextOutline {
        rule: FillRule::NonZero,
        contours: Arc::from([OutlineContour {
            start: [0.0, 0.0],
            segments: Box::from([OutlineSegment::Line([10.0, 0.0]), OutlineSegment::Line([10.0, 10.0]), OutlineSegment::Line([0.0, 10.0])]),
        }]),
    }]);
    sil_only.playback.instances = Box::from([ResultInstance { outline: 0, glyph: None, cluster: None, transform: Affine64::default() }]);
    sil_only.playback.silhouette = Box::from([CoverageRef::Instance(0)]);
    let sil_only = decode(&encode_result(&sil_only));
    assert!(!sil_only.waits(), "blank with only a silhouette does not wait");
    let (vo, _) = VectorObject::default().with_text(&story, &frame, &sil_only, &[], Affine64::default()).unwrap();
    assert!(!vo.has_unset_texts() && vo.unset_texts().is_empty());

    let mut with_shaper = beta_pending.clone();
    with_shaper.playback.stamp.shaper = Arc::from("harfrust/0.15.0");
    let mut with_unicode = beta_pending.clone();
    with_unicode.playback.stamp.unicode = Arc::from("17.0");
    let mut with_hash = beta_pending.clone();
    with_hash.playback.stamp.data_hash = Some([7; 32]);
    let mut with_face = beta_pending.clone();
    with_face.faces = Box::from([ActualFace {
        descriptor: FontDescriptor::new(vec![Arc::from("Sans")]), axes: Box::default(), synthesis: 0, reason: MatchReason::Exact,
    }]);
    let mut with_hint = beta_pending.clone();
    with_hint.hints = Box::from([FaceHint {
        digest: [3; 32], face: 0, axes: Box::default(), class: FamilyClass::Sans, x_height: Some(0.5), scripts: Box::default(),
    }]);
    let mut with_outline = beta_pending.clone();
    with_outline.playback.outlines = sil_only.playback.outlines.clone();
    let mut with_instance = with_outline.clone();
    with_instance.playback.instances = sil_only.playback.instances.clone();
    assert!(!with_hint.waits(), "hints disqualifies waiting");
    for (name, res) in [
        ("shaper", with_shaper), ("unicode", with_unicode), ("data_hash", with_hash),
        ("faces", with_face), ("outlines", with_outline), ("instances", with_instance),
    ] {
        assert!(!decode(&encode_result(&res)).waits(), "{name} disqualifies waiting");
    }
}

#[test]
fn unbuildable_steps_lock_on_read_and_refuse_on_edit_while_folds_and_horizon_stay_valid() {
    let story = Story::plain("A", FontDescriptor::new(vec![Arc::from("Sans")]), CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
    let frame = Frame::point();
    let result = TextResult::waiting(TextRange::new(0, 1));
    let (vo, tid) = VectorObject::default().with_text(&story, &frame, &result, &[], Affine64::default()).unwrap();
    let quad = [[0., 0.], [100., 0.], [100., 100.], [0., 100.]];
    let unit_grid_controls: Box<[[f64; 2]]> = (0..4).flat_map(|j| (0..4).map(move |i| [i as f64 * 10., j as f64 * 10.])).collect();
    let split_grid_controls: Box<[[f64; 2]]> = (0..4).flat_map(|j| (0..7).map(move |i| [i as f64 * 10., j as f64 * 10.])).collect();

    let unbuildable = [
        ("thin-bend", StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: [0., 0., 1e-308, 100.] }),
        ("overflow-bend", StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: [f64::MAX, 0., f64::MAX, 100.] }),
        ("thin-perspective", StepOp::Perspective { rect: [0., 0., 1e-308, 100.], corners: quad }),
        ("overflow-perspective", StepOp::Perspective { rect: [f64::MAX, 0., f64::MAX, 100.], corners: quad }),
        ("overflow-grid", StepOp::Grid { rect: [f64::MAX, 0., f64::MAX, 100.], u: Box::from([0., 1.]), v: Box::from([0., 1.]), controls: unit_grid_controls.clone() }),
        ("thin-split-grid", StepOp::Grid { rect: [0., 0., 1e-308, 100.], u: Box::from([0., 0.5, 1.]), v: Box::from([0., 1.]), controls: split_grid_controls }),
    ];
    for (name, op) in unbuildable {
        let err = decode_step_op(&encode_step_op(&op)).unwrap_err();
        assert_eq!((err.outcome, err.rule), (CheckOutcome::Picture, 27), "{name} decode outcome");
        let steps = Arc::new(StepList::new(vec![
            StepEntry::Map { op: Arc::new(op.clone()), unknown: None },
            StepEntry::Contents { unknown: None },
        ]));
        assert!(vo.set_item_steps(tid, Some(steps.clone())).is_err(), "{name} edit must be refused");
        let mut item = vo.text_item(tid).unwrap().clone();
        item.steps = Some(steps);
        let chunk_bytes = vector_records::encode_chunk(&VectorObject::from_records(vec![Record::Text(Box::new(item))]).chunks()[0]);
        assert!(
            matches!(vector_records::decode_chunk(&chunk_bytes, 3, &mut Reading::slots(2)), Err(super::values::DecodeError::Unsupported(_))),
            "{name} chunk read must lock layer as Picture/Unsupported",
        );
    }

    let fold_controls: Box<[[f64; 2]]> = (0..4).flat_map(|j| {
        [0., 100. / 3., 200. / 3., 100., 200. / 3., 100. / 3., 0.].into_iter().map(move |x| [x, 100. * j as f64 / 3.])
    }).collect();
    let zero_deriv_controls: Box<[[f64; 2]]> = vec![[50., 50.]; 16].into();
    let legal = [
        ("normal-bend", StepOp::Bend { style: 1, vertical: false, bend: 0.5, hd: 0., vd: 0., rect: [0., 0., 100., 20.] }),
        ("folded-grid", StepOp::Grid { rect: [0., 0., 100., 100.], u: Box::from([0., 0.5, 1.]), v: Box::from([0., 1.]), controls: fold_controls }),
        ("zero-deriv-grid", StepOp::Grid { rect: [0., 0., 100., 100.], u: Box::from([0., 1.]), v: Box::from([0., 1.]), controls: zero_deriv_controls }),
        ("horizon-perspective", StepOp::Perspective { rect: [0., 0., 50., 100.], corners: [[0., 0.], [100., 0.], [100., 200.], [0., 100.]] }),
    ];
    for (name, op) in legal {
        assert_eq!(decode_step_op(&encode_step_op(&op)).unwrap_or_else(|e| panic!("{name} decodes: {e:?}")), op);
        let steps = Arc::new(StepList::new(vec![
            StepEntry::Map { op: Arc::new(op), unknown: None },
            StepEntry::Contents { unknown: None },
        ]));
        assert!(vo.set_item_steps(tid, Some(steps)).is_ok(), "{name} edit stays legal");
    }
}
