use super::text_frame::resolve_vector_texts;
use super::text_tests::{decode_frame, decode_result, decode_story};
use super::text_wire::WireWriter;
use super::values::DecodeError;
use super::vector_records::{self, PaintStreamContext, Reading};
use crate::authored::{
    Image, PortableId, Resource,
    text::*,
    vector::{Record, Slot},
};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, atomic::AtomicBool};

fn u(v: u64) -> Vec<u8> { let mut w = WireWriter::new(); w.u(v); w.into_bytes() }
fn q(vals: &[f64]) -> Vec<u8> { let mut w = WireWriter::new(); for &v in vals { w.raw(&v.to_le_bytes()); } w.into_bytes() }
fn h(v: f32) -> Vec<u8> { v.to_le_bytes().to_vec() }
fn blob(b: &[u8]) -> Vec<u8> { let mut w = WireWriter::new(); w.blob(b); w.into_bytes() }
fn attr(num: u64, flags: u8, val: &[u8]) -> Vec<u8> { let mut w = WireWriter::new(); w.attr(num, flags, val); w.into_bytes() }
fn seq(items: &[&[u8]]) -> Vec<u8> {
    let mut out = u(items.len() as u64);
    for it in items { out.extend_from_slice(it); }
    out
}
fn cat(parts: &[&[u8]]) -> Vec<u8> { parts.iter().flat_map(|p| p.iter().copied()).collect() }
fn record(kind: u64, props: &[u8], id: u64, flags: u64) -> Vec<u8> {
    let mut out = u((kind << 4) | flags);
    out.extend(u(id));
    out.extend(blob(props));
    out
}
fn draw_op(op: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![op];
    out.extend(blob(body));
    out
}
fn coverage(refs: &[(u8, u64)]) -> Vec<u8> {
    let mut out = u(refs.len() as u64);
    for &(k, idx) in refs { out.push(k); out.extend(u(idx)); }
    out
}
fn length(unit: u8, val: f64) -> Vec<u8> {
    let mut out = vec![unit];
    out.extend(val.to_le_bytes());
    out
}
fn identity() -> Vec<u8> { q(&[1., 0., 0., 1., 0., 0.]) }
fn black_color_rec() -> Vec<u8> {
    let mut c = vec![0u8; 18];
    c[14..18].copy_from_slice(&1.0f32.to_le_bytes());
    record(4, &attr(13, 0, &c), 0, 0)
}
fn black_fill() -> Vec<u8> { record(2, &attr(7, 12, &black_color_rec()), 0, 0) }
fn shape_op(refs: &[(u8, u64)]) -> Vec<u8> {
    let paint = record(3, &attr(7, 12, &black_color_rec()), 0, 0);
    draw_op(0, &cat(&[&coverage(refs), &blob(&paint)]))
}
fn group_op(opacity: f64, children: &[&[u8]]) -> Vec<u8> { draw_op(2, &cat(&[&q(&[opacity]), &seq(children)])) }
fn image_op(key: u64, matrix: &[u8], sampling: u8) -> Vec<u8> {
    draw_op(1, &cat(&[&u(key), matrix, &[sampling, 0, 0]]))
}
fn scene(number: u64, kind: u8, key: u64, opacity: f64) -> Vec<u8> {
    let s0 = shape_op(&[(0, 0)]);
    let s1 = shape_op(&[(kind, number), (0, 1)]);
    let im = image_op(key, &identity(), 1);
    let s2 = shape_op(&[(0, 1)]);
    let inner = group_op(opacity, &[&s1, &im, &s2]);
    let outer = group_op(0.5, &[&s0, &inner]);
    seq(&[&outer])
}

fn unhex(s: &str) -> Vec<u8> {
    let hex: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    hex.as_chunks::<2>().0.iter().map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect()
}

fn spec_s() -> Vec<u8> {
    unhex("20 01 41 40 07 01 05 20 03 01 01 41 60 05 01 03 20 01 00 80 01 02 01 00 a0 01 03 01 01 00 c0 01 03 01 00 00 e0 01 09 01 01 04 00 01 03 20 01 00 a0 02 01 02")
}
fn spec_f() -> Vec<u8> {
    unhex("20 01 01 40 10 00 00 00 00 00 00 30 40 00 00 00 00 00 00 40 40")
}
fn spec_r() -> Vec<u8> {
    let bytes = unhex(
        "20 02 00 01 \
         40 05 01 00 00 00 00 \
         60 01 00 \
         80 01 01 00 \
         a0 01 01 00 \
         c0 01 1e 01 00 01 00 00 00 00 00 00 00 00 02 \
         00 00 00 80 3f 00 00 00 00 \
         00 00 00 00 00 00 00 80 3f \
         e0 01 34 01 00 00 00 \
         00 00 00 00 00 00 f0 3f 00 00 00 00 00 00 00 00 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 f0 3f \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 \
         80 02 25 01 00 22 01 00 00 1e 20 00 1b ec 01 18 40 00 15 a0 03 12 \
         00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 80 3f \
         a0 02 03 01 00 00 \
         c0 02 08 00 00 00 00 00 00 f0 3f",
    );
    assert_eq!(bytes.len(), 167);
    bytes
}

fn with_fields(base: &[u8], changes: &[(u64, u8, Option<&[u8]>)]) -> Vec<u8> {
    let mut map: BTreeMap<u64, (u8, Vec<u8>)> = BTreeMap::new();
    let mut set = super::text_wire::SetReader::new(base);
    while let Some((n, f, v)) = set.next_attr().unwrap() { map.insert(n, (f, v.to_vec())); }
    for &(n, f, v) in changes {
        match v {
            Some(bytes) => { map.insert(n, (f, bytes.to_vec())); }
            None => { map.remove(&n); }
        }
    }
    let mut out = Vec::new();
    for (n, (f, v)) in map { out.extend(attr(n, f, &v)); }
    out
}

fn mark(key: u64, start: u64, end: u64, kind: u8, content: &[u8]) -> Vec<u8> {
    cat(&[&u(key), &[kind], &u(start), &u(end - start), &blob(content)])
}

fn source_s(text: &[u8], cid: u64, early: &[u8], extras: &[u8], marks: &[&[u8]], late: &[u8]) -> Vec<u8> {
    let d = cat(&[&attr(1, 0, &seq(&[&blob(b"A")])), early]);
    let c = cat(&[&attr(1, 0, &u(cid)), extras]);
    let s5_row = cat(&[&u(text.len() as u64), &u(0)]);
    let s6_row = cat(&[&u(0), &u(0)]);
    let mut out = Vec::new();
    out.extend(attr(1, 0, text));
    out.extend(attr(2, 0, &seq(&[&blob(&d)])));
    out.extend(attr(3, 0, &seq(&[&blob(&c)])));
    out.extend(attr(4, 0, &seq(&[&blob(b"")])));
    out.extend(attr(5, 0, &seq(&[&s5_row])));
    out.extend(attr(6, 0, &seq(&[&s6_row])));
    out.extend(attr(7, 0, &seq(marks)));
    out.extend(attr(9, 0, &u(12)));
    out.extend_from_slice(late);
    out
}

fn area_f(index: u64, key: u64, suffix: &[u8]) -> Vec<u8> {
    let op = cat(&[&[1], &u(index), &u(key)]);
    let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
    cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg])), suffix])
}

fn path_f(start: Option<&[u8]>, end: Option<&[u8]>) -> Vec<u8> {
    let curve = cat(&[&u(1), &u(2), &[0, 0, 0, 0, 0], &u(512), &u(0)]);
    let mut out = cat(&[&attr(1, 0, &[2]), &attr(3, 0, &curve)]);
    if let Some(s) = start { out.extend(attr(4, 0, s)); }
    if let Some(e) = end { out.extend(attr(5, 0, e)); }
    out
}

fn line_geo(points: &[(i64, i64)], closed: bool) -> Vec<u8> {
    let mut out = cat(&[&u(1), &u(points.len() as u64), &[u8::from(closed)]]);
    let (mut x0, mut y0) = (0i64, 0i64);
    for &(x, y) in points {
        out.push(0);
        for d in [(x - x0) * 256, (y - y0) * 256] {
            let zz = if d >= 0 { (d as u64) * 2 } else { ((-d) as u64) * 2 - 1 };
            out.extend(u(zz));
        }
        x0 = x;
        y0 = y;
    }
    out
}

fn rect_geo() -> Vec<u8> { line_geo(&[(0, 0), (10, 0), (10, 10), (0, 10)], true) }
fn spine_geo() -> Vec<u8> { line_geo(&[(5, 0), (5, 3)], false) }
fn rect_fingerprint() -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let props = attr(1, 0, &rect_geo());
    let mut h = Sha256::new();
    h.update(u(16));
    h.update(&props);
    h.finalize()[..16].try_into().unwrap()
}

fn balloon_recipe(body: u64, owner: u64, next_key: u64, scale: f64, digest: [u8; 16]) -> Vec<u8> {
    let rg = rect_geo();
    let head = cat(&[&u(body), &[5], &q(&[0., 0., 10., 10., 0., 5., 5., scale]), &blob(&cat(&[&rg, &[0]]))]);
    let tail = cat(&[&u(2), &[0], &u(owner), &q(&[0.125]), &spine_geo(), &q(&[1.]), &blob(b"")]);
    cat(&[&[5], &u(next_key), &seq(&[&head]), &seq(&[&tail]), &digest])
}

#[derive(Clone, Copy)]
enum SlotKind { Story, Result, Image, Other }

fn build_slots(kinds: &[SlotKind], story: &[u8], result: &[u8], img: &Image) -> Arc<[Slot]> {
    kinds.iter().map(|k| match k {
        SlotKind::Story => Slot::TextStory(Resource::from(story.to_vec())),
        SlotKind::Result => Slot::TextResult(Resource::from(result.to_vec())),
        SlotKind::Image => Slot::Image(img.clone()),
        SlotKind::Other => Slot::TextStory(Resource::from(vec![])),
    }).collect()
}

fn build_r_for_refs(ink: &[u8], silhouette: &[u8], costs: &[usize]) -> Vec<u8> {
    let mut r6_body = u(costs.len() as u64);
    for &cost in costs {
        assert!(cost >= 1);
        let segs = cost - 1;
        r6_body.push(0);
        r6_body.extend(u(1));
        r6_body.extend_from_slice(&[0u8; 8]);
        r6_body.extend(u(segs as u64));
        for i in 0..segs {
            r6_body.push(0);
            r6_body.extend_from_slice(&((i as f32) + 1.0).to_le_bytes());
            r6_body.extend_from_slice(&0.0f32.to_le_bytes());
        }
    }
    let mut r7_body = u(costs.len() as u64);
    for i in 0..costs.len() {
        r7_body.extend(u(i as u64));
        r7_body.push(0);
        r7_body.push(0);
        r7_body.extend(identity());
    }
    cat(&[
        &attr(1, 0, &cat(&[&u(0), &u(1)])),
        &attr(2, 0, &[1, 0, 0, 0, 0]),
        &attr(3, 0, &[0]),
        &attr(4, 0, &[0]),
        &attr(5, 0, &[0]),
        &attr(6, 0, &r6_body),
        &attr(7, 0, &r7_body),
        &attr(8, 0, ink),
        &attr(9, 0, silhouette),
        &attr(10, 0, &q(&[1.])),
    ])
}

fn decode_error_outcome(err: &DecodeError) -> CheckOutcome {
    match err {
        DecodeError::Unsupported(_) => CheckOutcome::Picture,
        _ => CheckOutcome::Invalid,
    }
}

fn run_refs(ink: &[u8], silhouette: &[u8], media: &[usize], slot_kinds: &[SlotKind], costs: &[usize], img: &Image) -> CheckOutcome {
    if media.iter().any(|&s| s >= slot_kinds.len()) {
        let mut props = Vec::new();
        props.extend(attr(15, 8, &u(0)));
        props.extend(attr(16, 8, &u(1)));
        props.extend(attr(18, 0, &spec_f()));
        let mut mbytes = Vec::new();
        for &m in media { mbytes.extend(u(m as u64)); }
        props.extend(attr(19, 8, &mbytes));
        let chunk = record(5, &props, 1, 0);
        return match vector_records::decode_chunk(&chunk, 1, &mut Reading::slots(slot_kinds.len())) {
            Err(e) => decode_error_outcome(&e),
            Ok(_) => CheckOutcome::Fine,
        };
    }
    let r = build_r_for_refs(ink, silhouette, costs);
    let slots = build_slots(slot_kinds, &spec_s(), &r, img);
    let mut state = CheckState::default();
    match decode_result(&r, media, &slots, None, None, &mut state) {
        Err(e) => e.outcome,
        Ok(_) => state.resolve(),
    }
}

fn run_combination(
    parts: [&[u8]; 3], links: &[u64], media: &[usize],
    slot_kinds: &[SlotKind], img: &Image, balloon_scale: f64,
) -> CheckOutcome {
    let [story, frame, result] = parts;
    let mut text_props = Vec::new();
    text_props.extend(attr(15, 8, &u(0)));
    text_props.extend(attr(16, 8, &u(1)));
    text_props.extend(attr(18, 0, frame));
    if !media.is_empty() {
        let mut mb = Vec::new();
        for &m in media { mb.extend(u(m as u64)); }
        text_props.extend(attr(19, 8, &mb));
    }
    if !links.is_empty() {
        let mut lb = Vec::new();
        for &l in links { lb.extend(u(l)); }
        text_props.extend(attr(22, 4, &lb));
    }
    let rg = rect_geo();
    let rec_text = record(5, &text_props, 1, 0);
    let rec_group = cat(&[&record(8, b"", 2, 4), &[0]]);
    let rec_plain = record(1, &attr(1, 0, &rg), 3, 0);
    let rec_balloon = record(1, &cat(&[&attr(1, 0, &rg), &attr(14, 1, &balloon_recipe(1, 1, 3, balloon_scale, rect_fingerprint()))]), 4, 0);
    let rec_stale = record(1, &cat(&[&attr(1, 0, &rg), &attr(14, 1, &balloon_recipe(1, 1, 3, 1.0, [0; 16]))]), 5, 0);
    let chunk_bytes = cat(&[&rec_text, &rec_group, &rec_plain, &rec_balloon, &rec_stale]);
    let mut reading = Reading::slots(slot_kinds.len());
    let chunk = match vector_records::decode_chunk(&chunk_bytes, 6, &mut reading) {
        Ok(c) => c,
        Err(e) => return decode_error_outcome(&e),
    };
    let mut chunks = vec![Resource::from(Arc::new(chunk))];
    let slots = build_slots(slot_kinds, story, result, img);
    if let Err(e) = resolve_vector_texts(&mut chunks, &slots) {
        return decode_error_outcome(&e);
    }
    let Some(Record::Text(t)) = chunks[0].records().first() else { unreachable!() };
    if t.state.is_settled() {
        CheckOutcome::Settled
    } else {
        let mut st = CheckState::default();
        let s = decode_story(story, media.len(), &mut st).unwrap();
        let f = decode_frame(frame, links.len(), &mut st).unwrap();
        let _ = decode_result(result, media, &slots, s.as_ref(), f.as_ref(), &mut st).unwrap();
        st.resolve()
    }
}

fn fragment_row(index: u64, region: u64) -> Vec<u8> {
    cat(&[&u(0), &u(1), &[0], &q(&[0., 0., 1., 0., 16., 4.]), &u(index), &u(region)])
}
fn cluster_row(frag: u64, caret: u64, affinity: u8) -> Vec<u8> {
    let stop = cat(&[&u(caret), &q(&[1., 0.]), &[affinity]]);
    cat(&[&u(frag), &u(0), &u(1), &[0, 0, 0], &q(&[0., 0., 1., 0.]), &seq(&[&stop])])
}

fn run_maps(rows: &[Vec<u8>], clusters: &[Vec<u8>], opaque: bool, img: &Image) -> CheckOutcome {
    let r4_refs: Vec<&[u8]> = rows.iter().map(Vec::as_slice).collect();
    let r5_refs: Vec<&[u8]> = clusters.iter().map(Vec::as_slice).collect();
    let r = with_fields(&spec_r(), &[(4, 0, Some(&seq(&r4_refs))), (5, 0, Some(&seq(&r5_refs)))]);
    let s_bytes = source_s(b"A", 0, b"", b"", &[], b"");
    let mut st = CheckState::default();
    let s = decode_story(&s_bytes, 0, &mut st).unwrap().unwrap();
    let op0 = cat(&[&[1], &u(0), &u(0)]);
    let reg = cat(&[&seq(&[&op0]), &[1], &q(&[0.])]);
    let f_bytes = cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&reg, &reg]))]);
    let f = decode_frame(&f_bytes, 1, &mut st).unwrap().unwrap();
    let slots = build_slots(&[SlotKind::Story, SlotKind::Result, SlotKind::Image], &s_bytes, &r, img);
    let mut r_state = CheckState::default();
    if opaque { r_state.settle(8, "opaque story"); }
    let (s_ref, f_ref) = if opaque { (None, None) } else { (Some(&s), Some(&f)) };
    match decode_result(&r, &[], &slots, s_ref, f_ref, &mut r_state) {
        Err(e) => e.outcome,
        Ok(_) => r_state.resolve(),
    }
}

fn hint_row(key: u64, script: &[u8; 4], x: f32, family: u8) -> Vec<u8> {
    cat(&[&[0u8; 32], &u(key), &[0], &[family, 1], &h(x), &seq(&[script])])
}

fn run_hints(raw_r11_attr: &[u8], expected_keys: Option<&[u64]>, img: &Image) -> CheckOutcome {
    let mut d0 = cat(&[&attr(1, 0, &seq(&[&blob(b"A")])), &attr(8, 0, &u(0)), &attr(9, 0, &[0u8; 32])]);
    let d1 = cat(&[&attr(1, 0, &seq(&[&blob(b"B")])), &attr(8, 0, &u(1)), &attr(9, 0, &[0u8; 32])]);
    let face0 = cat(&[&blob(&d0), &[0, 0, 0]]);
    let face1 = cat(&[&blob(&d1), &[0, 0, 0]]);
    d0.clear();
    let base_r = with_fields(&spec_r(), &[(3, 0, Some(&seq(&[&face0, &face1])))]);
    let full_r = cat(&[&base_r, raw_r11_attr]);
    let slots = build_slots(&[SlotKind::Story, SlotKind::Result, SlotKind::Image], &spec_s(), &full_r, img);
    let mut state = CheckState::default();
    match decode_result(&full_r, &[], &slots, None, None, &mut state) {
        Err(e) => e.outcome,
        Ok(dec) => {
            if let Some(want) = expected_keys {
                let got: Vec<u64> = dec.full.unwrap().hints.iter().map(|hint| hint.face).collect();
                let mut got_sorted = got.clone();
                let mut want_sorted = want.to_vec();
                got_sorted.sort();
                want_sorted.sort();
                assert_eq!(got_sorted, want_sorted);
            }
            state.resolve()
        }
    }
}

fn outer_depth_records(n: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::with_capacity(2 * n + 1);
    for i in 0..n { out.push(record(8, b"", 2 + i as u64, 4)); }
    let text_props = cat(&[
        &attr(3, 12, &cat(&[&black_fill(), &record(6, b"", 0, 0)])),
        &attr(15, 8, &u(0)),
        &attr(16, 8, &u(1)),
        &attr(18, 0, &spec_f()),
    ]);
    out.push(record(5, &text_props, 1, 0));
    for _ in 0..n { out.push(vec![0]); }
    out
}

fn run_depth(records: &[Vec<u8>]) -> CheckOutcome {
    let mut reading = Reading::slots(2);
    for group in records.chunks(64) {
        let raw: Vec<u8> = group.iter().flat_map(|r| r.iter().copied()).collect();
        if let Err(e) = vector_records::decode_chunk(&raw, group.len(), &mut reading) {
            return decode_error_outcome(&e);
        }
    }
    if reading.open != 0 { return CheckOutcome::Invalid; }
    if reading.uses_new_vocab && reading.max_combined_depth > MAX_TEXT_DEPTH { return CheckOutcome::Picture; }
    CheckOutcome::Fine
}

fn zlib_compress(data: &[u8]) -> Vec<u8> {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::none());
    enc.write_all(data).unwrap();
    enc.finish().unwrap()
}

fn padded_deflate(clear: &[u8], blocks: usize) -> Vec<u8> {
    let base = zlib_compress(clear);
    let mut out = Vec::new();
    out.extend_from_slice(&base[..2]);
    for _ in 0..blocks { out.extend_from_slice(&[0, 0, 0, 255, 255]); }
    out.extend_from_slice(&base[2..]);
    out
}

fn run_compressed(stored: &[u8], decoded: u64) -> CheckOutcome {
    let cancel = AtomicBool::new(false);
    let doc = crate::Document::new(PortableId::random(), 16, 16, crate::DocumentNames { paint: "p".into(), paper: "b".into() });
    let capture = crate::Editor::new(doc).capture(1, Default::default()).unwrap();
    let prepared = super::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap();
    let mut manifest_val: serde_json::Value = serde_json::from_slice(prepared.manifest()).unwrap();
    let id = PortableId::random();
    let crc = crc32fast::hash(stored);
    let mut base_pack = Vec::new();
    std::io::Read::read_to_end(&mut prepared.resources().reader(&cancel), &mut base_pack).unwrap();
    let offset = base_pack.len();
    base_pack.extend_from_slice(stored);
    manifest_val["resources"].as_array_mut().unwrap().push(json!({
        "id": id,
        "type": "capy.text-story/1",
        "data": {"decoded_bytes": decoded.to_string()},
        "encoding": "capy.deflate-bytes/1",
        "location": {"pack": "data/tiles-1.bin", "offset": offset.to_string()},
        "bytes": stored.len().to_string(),
        "crc32": format!("{crc:08x}"),
    }));
    let manifest_bytes = manifest_val.to_string().into_bytes();
    let mut zip_bytes = Vec::new();
    let mut mime = std::io::Cursor::new(super::archive::MIMETYPE);
    let mut man = std::io::Cursor::new(manifest_bytes.as_slice());
    let mut p0 = std::io::Cursor::new(base_pack.as_slice());
    let mut members = vec![
        super::archive::InputMember { name: "mimetype", length: super::archive::MIMETYPE.len() as u64, crc32: super::archive::crc32(super::archive::MIMETYPE), input: &mut mime },
        super::archive::InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: super::archive::crc32(&manifest_bytes), input: &mut man },
        super::archive::InputMember { name: "data/tiles-1.bin", length: base_pack.len() as u64, crc32: super::archive::crc32(&base_pack), input: &mut p0 },
    ];
    super::archive::write_archive(&mut zip_bytes, &mut members, 1 << 20).unwrap();
    let dir = super::archive::Directory::read(&mut std::io::Cursor::new(&zip_bytes), 64, 1 << 20).unwrap();
    let super::manifest::ManifestRead::Known(manifest) = super::manifest::Manifest::parse(&manifest_bytes, &dir, Default::default()).unwrap() else {
        panic!("expected known manifest");
    };
    let backing = super::ImmutableBacking::new(Arc::new(Arc::<[u8]>::from(zip_bytes))).unwrap();
    let mut reader = super::resources::ResourceReader::new(&manifest, &backing, &cancel, crate::ProjectLimits::default());
    match reader.bytes(&json!({"ref": id}), "capy.text-story/1", MAX_STORY_BYTES) {
        Ok(_) => CheckOutcome::Fine,
        Err(e) => decode_error_outcome(&e),
    }
}

fn run_paint(owner: &str, paint: &[u8]) -> CheckOutcome {
    let mut state = CheckState::default();
    let res = match owner {
        "C3" => vector_records::decode_paint_stream(paint, 0, PaintStreamContext::StoryCharPaint, 0, &mut state).map(|_| ()),
        "R8" => vector_records::decode_paint_stream(paint, 0, PaintStreamContext::ResultPaint, 0, &mut state).map(|_| ()),
        "Text" => vector_records::decode_step_stream(paint, 0, PaintStreamContext::TextSteps, 0, &mut state).map(|_| ()),
        "treatment" => vector_records::decode_step_stream(paint, 0, PaintStreamContext::TreatmentPaints, 0, &mut state).map(|_| ()),
        _ => unreachable!(),
    };
    match res {
        Err(_) if matches!(owner, "C3" | "treatment") => CheckOutcome::Settled,
        Err(e) => e.outcome,
        Ok(()) => state.resolve(),
    }
}

fn run_fit(frame_kind: u8, auto_block: bool, fit_bytes: &[u8], applied: f64, has_target: bool, img: &Image) -> CheckOutcome {
    let mut f = attr(1, 0, &[frame_kind]);
    let mut links: Vec<u64> = Vec::new();
    match frame_kind {
        1 => {
            f.extend(attr(2, 0, &q(&[40., 20.])));
            if auto_block { f.extend(attr(9, 0, &[1])); }
        }
        2 => {
            let curve = cat(&[&u(1), &u(2), &[0, 0, 0, 0, 0], &u(512), &u(0)]);
            f.extend(attr(3, 0, &curve));
        }
        3 => {
            let (target_id, part) = if has_target { (4, 1) } else { (3, 0) };
            links.push(target_id);
            let op = cat(&[&[1], &u(0), &u(part)]);
            let reg = cat(&[&seq(&[&op]), &[1], &q(&[0.])]);
            f.extend(attr(10, 0, &seq(&[&reg])));
        }
        _ => unreachable!(),
    }
    f.extend(attr(12, 0, fit_bytes));
    let r = with_fields(&spec_r(), &[(10, 0, Some(&q(&[applied])))]);
    run_combination([&spec_s(), &f, &r], &links, &[], &[SlotKind::Story, SlotKind::Result, SlotKind::Image], img, applied)
}

fn run_balloon(recipe_val: &[u8], part: Option<u64>, img: &Image) -> CheckOutcome {
    let rg = rect_geo();
    let rec_path = record(1, &cat(&[&attr(1, 0, &rg), &attr(14, 1, recipe_val)]), 3, 0);
    if let Some(p) = part {
        let f = area_f(0, p, b"");
        let text_props = cat(&[
            &attr(15, 8, &u(0)),
            &attr(16, 8, &u(1)),
            &attr(18, 0, &f),
            &attr(22, 4, &u(3)),
        ]);
        let chunk_bytes = cat(&[&record(5, &text_props, 1, 0), &rec_path]);
        let chunk = vector_records::decode_chunk(&chunk_bytes, 2, &mut Reading::slots(2)).unwrap();
        let mut chunks = vec![Resource::from(Arc::new(chunk))];
        let slots = build_slots(&[SlotKind::Story, SlotKind::Result], &spec_s(), &spec_r(), img);
        resolve_vector_texts(&mut chunks, &slots).unwrap();
        let Record::Text(t) = &chunks[0].records()[0] else { unreachable!() };
        if t.state.is_settled() { CheckOutcome::Settled } else { CheckOutcome::Fine }
    } else {
        let chunk = vector_records::decode_chunk(&rec_path, 1, &mut Reading::default()).unwrap();
        let Record::Path(p) = &chunk.records()[0] else { unreachable!() };
        if p.balloon.is_some() {
            CheckOutcome::Fine
        } else {
            assert!(p.unknown.as_ref().is_some_and(|u| u.iter().any(|x| x.tag == vector_records::LIVE_SHAPE)));
            CheckOutcome::Ignore
        }
    }
}

#[test]
fn astra_190_outcome_cases() {
    use CheckOutcome::{Fine, Ignore, Invalid, Picture, Settled};
    let img = Image::new(crate::color::source::rgba8_source([4, 4], |_, _| [255, 0, 0, 255]));
    let s0 = spec_s();
    let f0 = spec_f();
    let r0 = spec_r();
    let unk = attr(31, 0, b"opaque");
    let settled = source_s(b"A", 9, b"", b"", &[], &unk);
    let mask = coverage(&[(0, 0), (1, 4), (0, 1)]);
    let std_slots = vec![SlotKind::Story, SlotKind::Result, SlotKind::Image];
    let remapped_slots = vec![
        SlotKind::Other, SlotKind::Other, SlotKind::Other, SlotKind::Other,
        SlotKind::Other, SlotKind::Other, SlotKind::Other, SlotKind::Image,
    ];
    let counts = vec![3usize, 5usize];
    let mut nested64 = image_op(0, &identity(), 1);
    for _ in 0..64 { nested64 = group_op(1., &[&nested64]); }
    let nested65 = group_op(1., &[&nested64]);

    type OutcomeCase = (String, CheckOutcome, Box<dyn FnOnce() -> CheckOutcome>);
    let mut cases: Vec<OutcomeCase> = Vec::new();
    let mut push = |label: &str, want: CheckOutcome, f: Box<dyn FnOnce() -> CheckOutcome>| {
        cases.push((label.to_owned(), want, f));
    };

    {
        let mut add_ref = |label: &str, want: CheckOutcome, ink: Vec<u8>, sil: Vec<u8>, media: Vec<usize>, slots: Vec<SlotKind>, costs: Vec<usize>| {
            let im = img.clone();
            push(label, want, Box::new(move || run_refs(&ink, &sil, &media, &slots, &costs, &im)));
        };
        add_ref("emoji border before image", Fine, scene(4, 1, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("remap V19 only", Fine, scene(4, 1, 0, 0.6), mask.clone(), vec![7], remapped_slots.clone(), counts.clone());
        add_ref("wrong image binding on second user", Picture, scene(4, 1, 0, 0.6), mask.clone(), vec![1], std_slots.clone(), counts.clone());
        add_ref("zero opacity still resolves", Fine, scene(4, 1, 0, 0.0), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("zero opacity bad media key", Invalid, scene(4, 1, 1, 0.0), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("unknown kind consumes index", Picture, scene(8, 2, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("future kind hides no later instance", Picture, seq(&[&shape_op(&[(9, 23), (0, 1)])]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("same number different namespace", Invalid, scene(4, 0, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("group is not image", Picture, scene(2, 1, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("shape self", Picture, scene(3, 1, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("stale R9 alone", Picture, scene(4, 1, 0, 0.6), coverage(&[(1, 3)]), vec![2], std_slots.clone(), counts.clone());
        add_ref("one past end, R8", Invalid, scene(6, 1, 0, 0.6), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("one past end, R9", Invalid, scene(4, 1, 0, 0.6), coverage(&[(1, 6)]), vec![2], std_slots.clone(), counts.clone());
        add_ref("unknown subtree", Picture, seq(&[&draw_op(17, b"?"), &image_op(0, &identity(), 1)]), coverage(&[(1, 4)]), vec![2], std_slots.clone(), vec![3]);
        add_ref("unknown sibling plus bad media", Picture, seq(&[&draw_op(17, b"?"), &image_op(1, &identity(), 1)]), mask.clone(), vec![2], std_slots.clone(), counts.clone());
        add_ref("unknown truncated extent", Invalid, seq(&[&[17, 2, 0]]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("unknown truncated ref", Invalid, seq(&[]), vec![1, 17], vec![2], std_slots.clone(), vec![3]);
        add_ref("old untagged shape", Invalid, seq(&[&draw_op(0, &cat(&[&seq(&[&u(0)]), &blob(&black_fill())]))]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("singular image", Fine, seq(&[&image_op(0, &q(&[0., 0., 0., 0., 1., 1.]), 1)]), coverage(&[(1, 0)]), vec![2], std_slots.clone(), vec![3]);
        add_ref("mixed backward and forward", Fine, seq(&[&image_op(0, &identity(), 1), &shape_op(&[(1, 0), (1, 2)]), &image_op(0, &identity(), 1)]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("shifted through one more group", Fine, seq(&[&group_op(1., &[&group_op(1., &[&shape_op(&[(1, 3)]), &image_op(0, &identity(), 1)])])]), coverage(&[(1, 3)]), vec![2], std_slots.clone(), vec![3]);
        add_ref("R8 group opacity range", Picture, seq(&[&group_op(1.1, &[])]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("R8 group opacity nan", Invalid, seq(&[&group_op(f64::NAN, &[])]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("unused V19 slot out of bounds", Invalid, seq(&[]), seq(&[]), vec![2, 3], std_slots.clone(), vec![3]);
        add_ref("independent mask and paint", Fine, seq(&[&shape_op(&[(0, 0)])]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("refs with no paints", Fine, seq(&[&draw_op(0, &cat(&[&coverage(&[(1, 1)]), &blob(b"")])), &image_op(0, &identity(), 1)]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("bad sampler", Picture, seq(&[&image_op(0, &identity(), 2)]), seq(&[]), vec![2], std_slots.clone(), vec![3]);
        add_ref("64 groups", Fine, seq(&[&nested64]), coverage(&[(1, 64)]), vec![2], std_slots.clone(), vec![3]);
        add_ref("65 groups", Picture, seq(&[&nested65]), coverage(&[(1, 65)]), vec![2], std_slots.clone(), vec![3]);
        for extra in [0usize, 1usize] {
            let mut ch: Vec<Vec<u8>> = vec![shape_op(&[(0, 0), (0, 0)]), group_op(1., &[]), group_op(1., &[])];
            for _ in 0..extra { ch.push(group_op(1., &[])); }
            let refs: Vec<&[u8]> = ch.iter().map(Vec::as_slice).collect();
            let ink = seq(&[&group_op(0., &refs)]);
            add_ref(&format!("expanded +{extra}"), if extra == 0 { Fine } else { Picture }, ink, coverage(&[(0, 0), (0, 0)]), vec![2], std_slots.clone(), vec![1_048_574]);
        }
        let moved = q(&[1., 0., 0., 1., 1., 0.]);
        add_ref("two placements one key", Fine, seq(&[&shape_op(&[(1, 2), (1, 2), (1, 3)]), &group_op(0., &[&image_op(0, &identity(), 1)]), &image_op(0, &moved, 1)]), coverage(&[(1, 2)]), vec![2], std_slots.clone(), vec![3]);
    }

    {
        let mut add_comb = |label: &str, want: CheckOutcome, s: Vec<u8>, f: Vec<u8>, r: Vec<u8>, links: Vec<u64>, media: Vec<usize>, slots: Vec<SlotKind>| {
            let im = img.clone();
            push(label, want, Box::new(move || run_combination([&s, &f, &r], &links, &media, &slots, &im, 1.0)));
        };
        add_comb("plain missing D", Settled, source_s(b"A", 9, b"", b"", &[], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("D before error", Settled, source_s(b"A", 9, &unk, b"", &[], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("S after error", Settled, settled.clone(), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("F after error", Settled, source_s(b"A", 9, b"", b"", &[], b""), cat(&[&f0, &unk]), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("required R after error", Settled, source_s(b"A", 9, b"", b"", &[], b""), f0.clone(), cat(&[&r0, &unk]), vec![], vec![2], std_slots.clone());
        add_comb("ignorable R after error", Settled, source_s(b"A", 9, b"", b"", &[], b""), f0.clone(), cat(&[&r0, &attr(31, 1, b"")]), vec![], vec![2], std_slots.clone());
        add_comb("ignorable S still settles", Settled, source_s(b"A", 9, b"", b"", &[], &attr(31, 1, b"")), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw private links skipped", Settled, settled.clone(), area_f(88, 42, b""), r0.clone(), vec![2], vec![2], std_slots.clone());
        add_comb("raw bad unused V19", Invalid, settled.clone(), f0.clone(), r0.clone(), vec![], vec![2, 3], std_slots.clone());
        add_comb("raw missing V22", Invalid, settled.clone(), f0.clone(), r0.clone(), vec![1, 90], vec![2], std_slots.clone());
        add_comb("raw zero V22", Invalid, settled.clone(), f0.clone(), r0.clone(), vec![0], vec![2], std_slots.clone());
        add_comb("raw out of R7", Invalid, settled.clone(), f0.clone(), with_fields(&r0, &[(9, 0, Some(&coverage(&[(0, 1)])))]), vec![], vec![2], std_slots.clone());
        add_comb("raw out of R8", Invalid, settled.clone(), f0.clone(), with_fields(&r0, &[(9, 0, Some(&coverage(&[(1, 1)])))]), vec![], vec![2], std_slots.clone());
        add_comb("raw unknown R8", Picture, settled.clone(), f0.clone(), with_fields(&r0, &[(8, 0, Some(&seq(&[&draw_op(17, b"")])))]), vec![], vec![2], std_slots.clone());
        add_comb("raw wrong image operand", Picture, settled.clone(), f0.clone(), with_fields(&r0, &[(9, 0, Some(&coverage(&[(1, 0)])))]), vec![], vec![2], std_slots.clone());
        add_comb("raw private R into S", Settled, settled.clone(), f0.clone(), with_fields(&r0, &[(1, 0, Some(&cat(&[&u(0), &u(999)])))]), vec![], vec![2], std_slots.clone());
        add_comb("known R into S", Settled, s0.clone(), f0.clone(), with_fields(&r0, &[(1, 0, Some(&cat(&[&u(0), &u(999)])))]), vec![], vec![2], std_slots.clone());
        add_comb("R1 start inside string", Settled, s0.clone(), f0.clone(), with_fields(&r0, &[(1, 0, Some(&cat(&[&u(1), &u(0)])))]), vec![], vec![2], std_slots.clone());
        add_comb("missing R1", Settled, s0.clone(), f0.clone(), with_fields(&r0, &[(1, 0, None)]), vec![], vec![2], std_slots.clone());
        add_comb("raw repeated key", Settled, cat(&[&settled, &unk]), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw decreasing key", Settled, cat(&[&settled, &attr(30, 0, b"")]), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw bad flags", Invalid, settled.clone(), f0.clone(), cat(&[&r0, &attr(11, 0, &seq(&[]))]), vec![], vec![2], std_slots.clone());
        add_comb("raw bad UTF-8", Settled, source_s(&[0xc0, 0x80], 0, b"", b"", &[], &unk), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw overlong U", Settled, cat(&[&settled, &[0x80, 0x88, 0x00, 0x00]]), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw incomplete C2", Settled, source_s(b"A", 0, &unk, &attr(2, 0, &q(&[20.])[..7]), &[], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw nan", Settled, source_s(b"A", 0, b"", &attr(2, 0, &q(&[f64::NAN])), &[], &unk), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw inf", Settled, source_s(b"A", 0, b"", &attr(2, 0, &q(&[f64::INFINITY])), &[], &unk), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw impossible count", Settled, with_fields(&settled, &[(7, 0, Some(&u(1_048_577)))]), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw unreadable span Set extent", Settled, source_s(b"A", 0, b"", b"", &[&mark(1, 0, 1, 8, &[0x20, 0x02, b'X'])], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("raw opaque F10 and truncated neighbor", Settled, s0.clone(), cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&[9]]), b"?"])])), &[0x80, 0x02, 0x04, b'x']]), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("future F10 hides unknown tail only", Settled, s0.clone(), cat(&[&attr(1, 0, &[3]), &attr(10, 0, &seq(&[&cat(&[&seq(&[&[9]]), b"?"])]))]), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("opaque span private bounds", Settled, source_s(b"A", 0, b"", b"", &[&mark(1, 0, 9, 8, b"")], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("known span private bounds", Settled, source_s(b"A", 0, b"", b"", &[&mark(1, 0, 9, 1, b"")], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("wrong point field", Settled, s0.clone(), cat(&[&attr(1, 0, &[0]), &attr(2, 0, &q(&[20., 40.]))]), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("links repeated, self, group and text", Fine, s0.clone(), f0.clone(), r0.clone(), vec![1, 1, 2], vec![2], std_slots.clone());
        add_comb("missing unused V22", Invalid, s0.clone(), f0.clone(), r0.clone(), vec![2, 99], vec![2], std_slots.clone());
        add_comb("missing private link", Settled, s0.clone(), area_f(0, 0, b""), r0.clone(), vec![], vec![2], std_slots.clone());
        for (target, part, want) in [
            (2, 0, Settled), (3, 0, Fine), (3, 1, Settled), (4, 0, Fine), (4, 1, Fine),
            (4, 2, Settled), (4, 9, Settled), (5, 0, Settled), (5, 1, Settled),
        ] {
            add_comb(&format!("link {target} part {part}"), want, s0.clone(), area_f(0, part, b""), r0.clone(), vec![target], vec![2], std_slots.clone());
        }
        type F45Case = (Option<Vec<u8>>, Option<Vec<u8>>, CheckOutcome);
        let f45_cases: Vec<F45Case> = vec![
            (None, None, Fine),
            (Some(length(2, 1.2)), None, Fine),
            (Some(length(0, 15.)), Some(length(2, 0.)), Fine),
            (Some(length(2, 0.5)), Some(length(2, 0.49)), Settled),
            (Some(length(2, 0.)), Some(length(0, -1.)), Fine),
            (None, Some(length(0, -1.)), Settled),
            (Some(length(0, 0.)), Some(length(0, 0.)), Fine),
            (Some(length(1, 0.2)), None, Settled),
            (None, Some(vec![0]), Settled),
            (None, Some(cat(&[&[1], &length(0, 0.)])), Settled),
        ];
        for (i, (st, en, want)) in f45_cases.into_iter().enumerate() {
            add_comb(&format!("F4 F5 pair {i}"), want, s0.clone(), path_f(st.as_deref(), en.as_deref()), r0.clone(), vec![], vec![2], std_slots.clone());
        }
        let long_ok: Vec<u8> = "abcdefgh-".repeat(14).into_bytes().into_iter().chain(*b"xy").collect();
        let long_bad: Vec<u8> = "abcdefgh-".repeat(14).into_bytes().into_iter().chain(*b"xyz").collect();
        let emoji64: Vec<u8> = "😀".repeat(64).into_bytes();
        let c_cases: Vec<(u64, Vec<u8>, CheckOutcome)> = vec![
            (7, length(1, 1.), Fine),
            (7, length(2, 1.), Settled),
            (7, cat(&[&[1], &length(1, 1.)]), Settled),
            (4, b"zH-Hant-CN".to_vec(), Fine),
            (4, vec![b'a'; 9], Settled),
            (4, vec![], Settled),
            (4, b"en-".to_vec(), Settled),
            (4, long_ok, Fine),
            (4, long_bad, Settled),
            (20, cat(&[&[2], &blob(&emoji64), &[0]]), Fine),
            (20, cat(&[&[2], &blob(&vec![b'a'; 257]), &[0]]), Settled),
            (20, cat(&[&[2], &blob(&[0xff]), &[0]]), Settled),
            (20, cat(&[&[2], &blob(b""), &[0]]), Settled),
            (20, cat(&[&[2], &blob(b"\n"), &[0]]), Settled),
            (20, cat(&[&[2], &blob("\u{2028}".as_bytes()), &[0]]), Settled),
        ];
        for (i, (typ, payload, want)) in c_cases.into_iter().enumerate() {
            add_comb(&format!("C{typ} case {i}"), want, source_s(b"A", 0, b"", &attr(typ, 0, &payload), &[], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        }
        let s7_cases: Vec<(Vec<Vec<u8>>, CheckOutcome)> = vec![
            (vec![mark(1, 2, 4, 1, b""), mark(2, 0, 2, 1, b"")], Settled),
            (vec![mark(1, 0, 3, 1, b""), mark(2, 1, 4, 1, b"")], Settled),
            (vec![mark(1, 0, 4, 1, b""), mark(1, 1, 2, 1, b"")], Settled),
            (vec![mark(1, 0, 4, 1, &attr(1, 0, &u(1))), mark(2, 0, 4, 1, b"")], Settled),
            (vec![mark(1, 0, 4, 1, b""), mark(2, 0, 4, 1, &attr(1, 0, &u(1)))], Fine),
            (vec![mark(1, 0, 4, 1, &cat(&[&attr(1, 0, &u(1)), &attr(5, 0, &length(0, 0.))]))], Settled),
            (vec![mark(1, 0, 4, 3, &attr(1, 0, &q(&[12.])))], Settled),
            (vec![mark(1, 0, 1, 5, &cat(&[&attr(1, 0, &seq(&[&cat(&[&u(1), &blob(b"")])])), &attr(3, 0, &u(0))]))], Fine),
            (vec![mark(1, 0, 1, 5, &cat(&[&attr(1, 0, &seq(&[&cat(&[&u(1), &blob(b"")])])), &attr(3, 0, &[1, 0])]))], Settled),
        ];
        for (i, (marks, want)) in s7_cases.into_iter().enumerate() {
            let mrefs: Vec<&[u8]> = marks.iter().map(Vec::as_slice).collect();
            let s = with_fields(&source_s(b"ABC\n", 0, b"", b"", &mrefs, b""), &[(6, 0, Some(&seq(&[&cat(&[&u(0), &u(0)]), &cat(&[&u(0), &u(0)])])))]);
            add_comb(&format!("S7 treatment, fit, reading {i}"), want, s, f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        }
        add_comb("UTF-8 middle", Settled, source_s("A字".as_bytes(), 0, b"", b"", &[&mark(1, 1, 2, 1, b"")], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("fit crosses fit", Settled, source_s(b"ABCD", 0, b"", b"", &[&mark(1, 0, 3, 3, &attr(1, 0, &q(&[12.]))), &mark(2, 1, 4, 3, &attr(1, 0, &q(&[12.])))], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
        add_comb("fit crosses treatment", Fine, source_s(b"ABCD", 0, b"", b"", &[&mark(1, 0, 3, 3, &attr(1, 0, &q(&[12.]))), &mark(2, 1, 4, 1, b"")], b""), f0.clone(), r0.clone(), vec![], vec![2], std_slots.clone());
    }

    {
        let fr0 = fragment_row(0, 0);
        let fr1 = fragment_row(1, 0);
        type MapCase<'a> = (&'a str, Vec<Vec<u8>>, Vec<Vec<u8>>, bool, CheckOutcome);
        let map_cases: Vec<MapCase<'_>> = vec![
            ("split row", vec![fr0.clone(), fr0.clone(), fr1.clone()], vec![cluster_row(0, 1, 0), cluster_row(2, 1, 0)], false, Fine),
            ("first row not zero", vec![fr1.clone()], vec![], false, Settled),
            ("row decreases", vec![fr0.clone(), fr1.clone(), fr0.clone()], vec![], false, Settled),
            ("row skipped", vec![fr0.clone(), fragment_row(2, 0)], vec![], false, Settled),
            ("region differs in row", vec![fr0.clone(), fragment_row(0, 1)], vec![], false, Settled),
            ("region decreases", vec![fragment_row(0, 1), fr1.clone()], vec![], false, Settled),
            ("cluster fragment decreases", vec![fr0.clone(), fr1.clone()], vec![cluster_row(1, 1, 0), cluster_row(0, 1, 0)], false, Settled),
            ("affinity future", vec![fr0.clone()], vec![cluster_row(0, 1, 8)], false, Settled),
            ("stale R5 pointer despite settlement", vec![fr0.clone()], vec![cluster_row(1, 1, 0)], true, Invalid),
            ("caret outside S", vec![fr0.clone()], vec![cluster_row(0, 2, 0)], false, Settled),
            ("caret domain opaque", vec![fr0.clone()], vec![cluster_row(0, 2, 0)], true, Settled),
        ];
        for (label, rows, clusts, opaque, want) in map_cases {
            let im = img.clone();
            push(label, want, Box::new(move || run_maps(&rows, &clusts, opaque, &im)));
        }
    }

    {
        let hint_cases: Vec<(&str, Vec<u8>, Vec<u64>, CheckOutcome)> = vec![
            ("future script", seq(&[&hint_row(1, b"Latn", 0.5, 1), &hint_row(0, b"Zzzz", 0.5, 1)]), vec![1, 0], Fine),
            ("lowercase script", seq(&[&hint_row(0, b"latn", 0.5, 1), &hint_row(1, b"Latn", 0.5, 1)]), vec![1], Ignore),
            ("hint wrong key", seq(&[&hint_row(7, b"Latn", 0.5, 1), &hint_row(0, b"Latn", 0.5, 1)]), vec![0], Ignore),
            ("class", seq(&[&hint_row(0, b"Latn", 0.5, 9), &hint_row(1, b"Latn", 0.5, 1)]), vec![1], Ignore),
            ("hint duplicate", seq(&[&hint_row(0, b"Latn", 0.5, 1), &hint_row(1, b"Latn", 0.5, 1), &hint_row(0, b"Latn", 0.5, 1)]), vec![1], Ignore),
            ("infinite x height", seq(&[&hint_row(0, b"Latn", f32::INFINITY, 1), &hint_row(1, b"Latn", 0.5, 1)]), vec![1], Ignore),
            ("hint truncated", { let h0 = hint_row(0, b"Latn", 0.5, 1); seq(&[&hint_row(1, b"Latn", 0.5, 1), &h0[..h0.len() - 1]]) }, vec![], Ignore),
            ("hint trailing", cat(&[&seq(&[&hint_row(0, b"Latn", 0.5, 1)]), b"?"]), vec![], Ignore),
            ("hint excessive count", u(65537), vec![], Ignore),
        ];
        for (label, val, retained, want) in hint_cases {
            let raw = attr(11, 1, &val);
            let im = img.clone();
            push(label, want, Box::new(move || run_hints(&raw, Some(&retained), &im)));
        }
        let h_ok = attr(11, 1, &seq(&[&hint_row(0, b"Latn", 0.5, 1)]));
        let im1 = img.clone();
        push("hint bad enclosing extent", Invalid, Box::new(move || run_hints(&h_ok[..h_ok.len() - 1], None, &im1)));
        let im2 = img.clone();
        let h_bad_flags = attr(11, 0, &seq(&[&hint_row(0, b"Latn", 0.5, 1)]));
        push("hint changed flags", Invalid, Box::new(move || run_hints(&h_bad_flags, None, &im2)));
        let im3 = img.clone();
        let h_unord = cat(&[&attr(11, 1, &seq(&[&hint_row(0, b"Latn", 0.5, 1)])), &attr(10, 0, &q(&[1.]))]);
        push("hint unordered", Invalid, Box::new(move || run_hints(&h_unord, None, &im3)));
    }

    {
        for i in [0usize, 61, 62, 63, 64] {
            let recs = outer_depth_records(i);
            push(&format!("combined depth {i}+2"), if i > 62 { Picture } else { Fine }, Box::new(move || run_depth(&recs)));
        }
        let mut unclosed = outer_depth_records(2);
        unclosed.pop();
        push("unclosed parent", Invalid, Box::new(move || run_depth(&unclosed)));
        let mut stray = outer_depth_records(1);
        stray.push(vec![0]);
        push("stray end", Invalid, Box::new(move || run_depth(&stray)));
    }

    {
        let on_bound = padded_deflate(&[b'e'; 10], 2);
        assert_eq!(on_bound.len() as u64, max_compressed_text_bytes(10));
        push("on stored bound", Fine, Box::new(move || run_compressed(&on_bound, 10)));
        let over_bound = padded_deflate(&[b'e'; 9], 2);
        assert_eq!(over_bound.len() as u64, max_compressed_text_bytes(9) + 1);
        push("one over stored bound", Picture, Box::new(move || run_compressed(&over_bound, 9)));
        let mut trailing = zlib_compress(b"x");
        trailing.push(b'z');
        push("DEFLATE trailing byte", Invalid, Box::new(move || run_compressed(&trailing, 1)));
        let mut short = zlib_compress(b"x");
        short.pop();
        push("DEFLATE short", Invalid, Box::new(move || run_compressed(&short, 1)));
        let mismatch = zlib_compress(b"x");
        push("DEFLATE decoded mismatch", Invalid, Box::new(move || run_compressed(&mismatch, 2)));
    }

    {
        let z64 = (-0.0f64).to_le_bytes();
        let frozen_f = path_f(Some(&cat(&[&[0], &z64])), None);
        let frozen_r = cat(&[&r0, &attr(11, 1, &seq(&[&hint_row(0, b"latn", 0.5, 1)]))]);
        let slots_a = std_slots.clone();
        let slots_b = vec![
            SlotKind::Story, SlotKind::Result, SlotKind::Other, SlotKind::Other,
            SlotKind::Other, SlotKind::Other, SlotKind::Other, SlotKind::Image,
        ];
        for (label, media, slots) in [
            ("retained tables (2, 2)", vec![2, 2], slots_a),
            ("retained tables (7, 7)", vec![7, 7], slots_b),
        ] {
            let (fs, ff, fr, im) = (settled.clone(), frozen_f.clone(), frozen_r.clone(), img.clone());
            push(label, Settled, Box::new(move || run_combination([&fs, &ff, &fr], &[1, 2, 2], &media, &slots, &im, 1.0)));
        }
    }

    {
        let contents = record(6, b"", 0, 0);
        let affine = record(7, &attr(21, 0, &cat(&[&[0], &identity()])), 0, 0);
        let fill = record(2, &cat(&[&attr(7, 12, &black_color_rec()), &attr(31, 1, b"X")]), 0, 0);
        let stroke = record(3, &cat(&[&attr(7, 12, &black_color_rec()), &attr(12, 0, &cat(&[&u(1), &u(0), &[5], &h(1.)]))]), 0, 0);
        let paint_cases: Vec<(&str, Vec<u8>, CheckOutcome)> = vec![
            ("C3", fill.clone(), Settled),
            ("R8", fill.clone(), Ignore),
            ("Text", cat(&[&fill, &contents]), Ignore),
            ("C3", record(77, b"", 0, 1), Settled),
            ("R8", record(77, b"", 0, 1), Ignore),
            ("R8", record(77, b"", 0, 9), Picture),
            ("C3", contents.clone(), Settled),
            ("R8", contents.clone(), Picture),
            ("C3", stroke.clone(), Settled),
            ("R8", stroke.clone(), Picture),
            ("Text", cat(&[&stroke, &contents]), Picture),
            ("Text", cat(&[&affine, &contents]), Fine),
            ("Text", affine.clone(), Picture),
            ("Text", cat(&[&contents, &contents]), Picture),
            ("treatment", cat(&[&affine, &contents]), Settled),
            ("treatment", contents.clone(), Fine),
            ("R8", record(2, &cat(&[&attr(7, 12, &black_color_rec()), &attr(25, 0, b"?")]), 0, 0), Picture),
            ("R8", record(2, &cat(&[&attr(7, 12, &black_color_rec()), &attr(25, 1, b"?")]), 0, 0), Ignore),
            ("R8", record(2, &cat(&[&attr(7, 12, &black_color_rec()), &attr(31, 1, b"x"), &attr(31, 1, b"y")]), 0, 0), Invalid),
            ("C3", fill[..fill.len() - 1].to_vec(), Settled),
            ("R8", fill[..fill.len() - 1].to_vec(), Invalid),
        ];
        for (i, (owner, bytes, want)) in paint_cases.into_iter().enumerate() {
            push(&format!("paint {owner} {i}"), want, Box::new(move || run_paint(owner, &bytes)));
        }
    }

    {
        let fit_cases: Vec<(u8, bool, Vec<u8>, f64, bool, CheckOutcome)> = vec![
            (1, true, cat(&[&[2], &q(&[0.5, 1.])]), 0.75, false, Settled),
            (1, true, cat(&[&[0], &q(&[1., 1.])]), 1.0, false, Fine),
            (1, false, cat(&[&[2], &q(&[0.5, 1.])]), 0.49, false, Settled),
            (3, false, cat(&[&[1], &q(&[1., 2.])]), 1.5, true, Fine),
            (3, false, cat(&[&[1], &q(&[1., 2.])]), 1.5, false, Settled),
            (2, false, cat(&[&[0], &q(&[1., 1.])]), 1.0, false, Settled),
            (1, false, cat(&[&[2], &q(&[1., 0.5])]), 0.75, false, Settled),
            (3, false, cat(&[&[1], &q(&[1.])]), 1.0, true, Settled),
        ];
        for (i, (kind, auto, bytes, applied, target, want)) in fit_cases.into_iter().enumerate() {
            let im = img.clone();
            push(&format!("fit {i}"), want, Box::new(move || run_fit(kind, auto, &bytes, applied, target, &im)));
        }
    }

    {
        let fp = rect_fingerprint();
        let trunc = { let mut b = balloon_recipe(1, 1, 3, 1.0, fp); b.pop(); b };
        let balloon_cases: Vec<(&str, Vec<u8>, Option<u64>, CheckOutcome)> = vec![
            ("balloon live", balloon_recipe(1, 1, 3, 1.0, fp), Some(1), Fine),
            ("balloon tail", balloon_recipe(1, 1, 3, 1.0, fp), Some(2), Settled),
            ("balloon missing", balloon_recipe(1, 1, 3, 1.0, fp), Some(3), Settled),
            ("balloon dangling body", balloon_recipe(1, 9, 3, 1.0, fp), None, Ignore),
            ("balloon dangling linked", balloon_recipe(1, 9, 3, 1.0, fp), Some(1), Settled),
            ("balloon spent counter", balloon_recipe(1, 1, 2, 1.0, fp), Some(1), Settled),
            ("balloon duplicate body and tail", balloon_recipe(2, 2, 3, 1.0, fp), None, Ignore),
            ("balloon fingerprint", balloon_recipe(1, 1, 3, 1.0, [0; 16]), Some(1), Settled),
            ("balloon truncated", trunc, None, Ignore),
        ];
        for (label, val, part, want) in balloon_cases {
            let im = img.clone();
            push(label, want, Box::new(move || run_balloon(&val, part, &im)));
        }
    }

    {
        let im1 = img.clone();
        push("row u64 max repeated", Settled, Box::new(move || run_maps(&[fragment_row(u64::MAX, 0), fragment_row(u64::MAX, 0)], &[], false, &im1)));
        let im2 = img.clone();
        push("row u64 max wrap to zero", Settled, Box::new(move || run_maps(&[fragment_row(u64::MAX, 0), fragment_row(0, 0)], &[], false, &im2)));
    }

    assert_eq!(cases.len(), 192);
    let mut seen = HashSet::with_capacity(192);
    let mut failures = Vec::new();
    for (label, want, run) in cases {
        assert!(seen.insert(label.clone()), "duplicate case label: {label}");
        let got = run();
        if got != want { failures.push(format!("{label:?}: expected {want:?}, got {got:?}")); }
    }
    assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
    assert_eq!(seen.len(), 192);

    let legacy_65 = record(99, &attr(99, 13, &cat(&[&record(100, b"", 0, 5).repeat(64), &[0u8; 64]])), 0, 1);
    assert!(vector_records::decode_chunk(&legacy_65, 1, &mut Reading::default()).is_ok());
    let legacy_66 = record(99, &attr(99, 13, &cat(&[&record(100, b"", 0, 5).repeat(65), &[0u8; 65]])), 0, 1);
    assert!(matches!(vector_records::decode_chunk(&legacy_66, 1, &mut Reading::default()), Err(DecodeError::Unsupported(_))));
}

#[test]
fn review4_reading_bisection_100k_and_r11_negative_axis_order() {
    use super::text_result::encode_result;
    use crate::authored::{
        Affine64,
        vector::{Fill, FillRule, Paint, PaintEntry, Style},
    };
    use crate::color::RgbColor;

    let n = 100_000usize;
    let text: Arc<str> = "a".repeat(n).into();
    let pairs: Box<[ReadingPair]> = (0..n).map(|_| ReadingPair { base_len: 1, text: "b".into() }).collect();
    let story = Story {
        text,
        fonts: Box::from([FontDescriptor::new(vec!["A".into()])]),
        chars: Box::from([CharStyle::new(0)]),
        paragraphs: Box::from([ParagraphStyle::default()]),
        runs: Box::from([(n as u64, 0)]),
        para_rows: Box::from([(0, 0)]),
        spans: Box::from([Span {
            mark: 1,
            range: TextRange::new(0, n as u64),
            body: SpanBody::Reading(ReadingSpan { pairs, layout: None, style: None, side: None, overhang: None }),
        }]),
        writing: None,
        next_mark: Some(2),
    };
    let frame = Frame::point();
    let fragments = Box::from([
        ResultFragment { source: ResultRef { base: TextRange::new(0, n as u64), aux: None }, origin: [0., 16.], tangent: [1., 0.], ascent: 16., descent: 4., row: 0, region: 0 },
        ResultFragment { source: ResultRef { base: TextRange::new(0, n as u64), aux: Some((1, TextRange::new(0, n as u64))) }, origin: [0., 4.], tangent: [1., 0.], ascent: 4., descent: 0., row: 0, region: 0 },
    ]);
    let mut clusters = Vec::with_capacity(n + 1);
    clusters.push(ResultCluster {
        fragment: 0,
        source: ResultRef { base: TextRange::new(0, n as u64), aux: None },
        primary_face: None,
        bidi_level: 0,
        origin: [0., 16.],
        advance: [n as f64, 0.],
        stops: Box::default(),
    });
    for i in 0..n as u64 {
        clusters.push(ResultCluster {
            fragment: 1,
            source: ResultRef { base: TextRange::new(i, 1), aux: Some((1, TextRange::new(i, 1))) },
            primary_face: None,
            bidi_level: 0,
            origin: [i as f64, 4.],
            advance: [1., 0.],
            stops: Box::default(),
        });
    }
    let result = TextResult {
        consumed: TextRange::new(0, n as u64),
        faces: Box::default(),
        fragments,
        clusters: clusters.into(),
        playback: TextPlayback {
            stamp: ResultStamp { mode: ResultMode::Native, composer: "capy/1".into(), shaper: "hb/1".into(), unicode: "16".into(), data_hash: None },
            outlines: Box::from([TextOutline {
                rule: FillRule::NonZero,
                contours: std::sync::Arc::from([OutlineContour { start: [0., 0.], segments: Box::from([OutlineSegment::Line([1., 0.]), OutlineSegment::Line([0., 1.])]) }]),
            }]),
            instances: Box::from([ResultInstance { outline: 0, glyph: None, cluster: Some(0), transform: Affine64::default() }]),
            ink: Box::from([ResultDraw::Shape {
                coverage: Box::from([CoverageRef::Instance(0)]),
                paints: Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::BLACK), unknown: None })])),
            }]),
            silhouette: Box::from([CoverageRef::Instance(0)]),
        },
        fit: 1.0,
        hints: Box::default(),
        unknown_ignorable: Box::default(),
    };
    let bytes = encode_result(&result);
    let mut st = CheckState::default();
    let decoded = decode_result(&bytes, &[], &[], Some(&story), Some(&frame), &mut st).unwrap();
    assert_eq!(st.resolve(), CheckOutcome::Fine);
    assert_eq!(decoded.full.unwrap().clusters.len(), n + 1);

    let digest = [0x55u8; 32];
    let mut desc = FontDescriptor::new(vec!["SlantSans".into()]);
    desc.digest = Some(digest);
    let slnt = Tag4(*b"slnt");
    let make_face = |val: f32| ActualFace { descriptor: desc.clone(), axes: Box::from([(slnt, val)]), synthesis: 0, reason: MatchReason::Exact };
    let make_hint = |val: f32| FaceHint { digest, face: 0, axes: Box::from([(slnt, val)]), class: FamilyClass::Sans, x_height: Some(0.5), scripts: Box::from([Tag4(*b"Latn")]) };
    let mut r_hints = result;
    r_hints.consumed = TextRange::new(0, 1);
    r_hints.fragments = Box::default();
    r_hints.clusters = Box::default();
    r_hints.playback.stamp.mode = ResultMode::SourceOutlines;
    r_hints.playback.instances[0].cluster = None;
    r_hints.faces = Box::from([make_face(10.), make_face(0.), make_face(-10.)]);
    r_hints.hints = Box::from([make_hint(10.), make_hint(0.), make_hint(-10.)]);
    let enc = encode_result(&r_hints);
    let mut st2 = CheckState::default();
    let dec2 = decode_result(&enc, &[], &[], None, None, &mut st2).unwrap().full.unwrap();
    assert_eq!(st2.resolve(), CheckOutcome::Fine);
    let order: Vec<f32> = dec2.hints.iter().map(|hint| hint.axes[0].1).collect();
    assert_eq!(order, vec![-10., 0., 10.]);
}
