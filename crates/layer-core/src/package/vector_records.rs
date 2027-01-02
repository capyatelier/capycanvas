use super::text_wire;
use super::values::{DecodeError, DecodeResult};
use crate::authored::{
    Affine64, Affine64Error,
    text::{
        CheckError, CheckOutcome, CheckResult, CheckState, GroupItem, MAX_FRAME_BYTES, MAX_LIST,
        StepEntry, StepList, TextItem, check_invertible,
    },
    vector::*,
};
use crate::color::{RgbColor, RgbSpace};
use std::sync::Arc;

pub const KIND_PARENT: u64 = PARENT;
const KIND_RESERVED: u64 = 8;
const KIND_FLAGS: u32 = 4;
const TAG_FLAGS: u32 = 5;
const TAG_RESERVED: u64 = 16;
const CLASS_SHIFT: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ValueClass { Data, Items, Slots, Nested }
impl ValueClass {
    fn of(tag: u64) -> Self { [Self::Data, Self::Items, Self::Slots, Self::Nested][(tag >> CLASS_SHIFT & 3) as usize] }
    const fn bits(self) -> u64 { (self as u64) << CLASS_SHIFT }
}
pub const fn kind_word(number: u64) -> u64 { number << KIND_FLAGS }
pub const fn tag_word(number: u64, flags: u64, class: ValueClass) -> u64 { number << TAG_FLAGS | flags | class.bits() }

pub const PATH: u64 = kind_word(1);
pub const FILL: u64 = kind_word(2);
pub const STROKE: u64 = kind_word(3);
pub const COLOR: u64 = kind_word(4);
pub const TEXT: u64 = kind_word(5);
pub const CONTENTS: u64 = kind_word(6);
pub const STEP: u64 = kind_word(7);
pub const GROUP: u64 = kind_word(8) | KIND_PARENT;
pub const GRADIENT: u64 = kind_word(9);
pub const ANCHOR: u64 = kind_word(11);

pub const GEOMETRY: u64 = tag_word(1, 0, ValueClass::Data);
pub const FILL_RULE: u64 = tag_word(2, 0, ValueClass::Data);
pub const STYLE: u64 = tag_word(3, 0, ValueClass::Nested);
pub const HIDDEN: u64 = tag_word(4, 0, ValueClass::Data);
pub const NAME: u64 = tag_word(5, IGNORABLE | COPY_SAFE, ValueClass::Data);
pub const LOCKED: u64 = tag_word(6, IGNORABLE | COPY_SAFE, ValueClass::Data);
pub const PAINT: u64 = tag_word(7, 0, ValueClass::Nested);
pub const WIDTH: u64 = tag_word(8, 0, ValueClass::Data);
pub const CAP: u64 = tag_word(9, 0, ValueClass::Data);
pub const JOIN: u64 = tag_word(10, 0, ValueClass::Data);
pub const MITER_LIMIT: u64 = tag_word(11, 0, ValueClass::Data);
pub const PROFILE: u64 = tag_word(12, 0, ValueClass::Data);
pub const COLOR_VALUE: u64 = tag_word(13, 0, ValueClass::Data);
pub const LIVE_SHAPE: u64 = tag_word(14, IGNORABLE, ValueClass::Data);
pub const TEXT_STORY: u64 = tag_word(15, 0, ValueClass::Slots);
pub const TEXT_RESULT: u64 = tag_word(16, 0, ValueClass::Slots);
pub const PLACEMENT: u64 = tag_word(17, 0, ValueClass::Data);
pub const TEXT_FRAME: u64 = tag_word(18, 0, ValueClass::Data);
pub const MEDIA_TABLE: u64 = tag_word(19, 0, ValueClass::Slots);
pub const STEP_OP: u64 = tag_word(21, 0, ValueClass::Data);
pub const LINK_TABLE: u64 = tag_word(22, 0, ValueClass::Items);
pub const ANCHOR_AFFINE: u64 = tag_word(23, 0, ValueClass::Data);
pub const CLIP: u64 = tag_word(25, 0, ValueClass::Data);
pub const GROUP_OPACITY: u64 = tag_word(26, 0, ValueClass::Data);
pub const GRADIENT_VALUE: u64 = tag_word(27, 0, ValueClass::Data);
pub const INK_PROFILE: u64 = tag_word(28, 0, ValueClass::Data);

pub struct Number { pub word: u64, pub name: &'static str, pub on: &'static [u64], pub since: u32 }
pub const KINDS: &[Number] = &[
    Number { word: PATH, name: "path", on: &[], since: 1 },
    Number { word: FILL, name: "fill", on: &[STYLE], since: 1 },
    Number { word: STROKE, name: "stroke", on: &[STYLE], since: 1 },
    Number { word: COLOR, name: "color", on: &[PAINT], since: 1 },
    Number { word: TEXT, name: "text", on: &[], since: 3 },
    Number { word: CONTENTS, name: "contents", on: &[STYLE], since: 3 },
    Number { word: STEP, name: "step", on: &[STYLE], since: 3 },
    Number { word: GROUP, name: "group", on: &[], since: 3 },
    Number { word: GRADIENT, name: "gradient", on: &[PAINT], since: 3 },
    Number { word: ANCHOR, name: "anchor", on: &[], since: 2 },
];
pub const TAGS: &[Number] = &[
    Number { word: GEOMETRY, name: "geometry", on: &[PATH], since: 1 },
    Number { word: FILL_RULE, name: "fill_rule", on: &[PATH], since: 1 },
    Number { word: STYLE, name: "style", on: &[PATH, TEXT, GROUP], since: 1 },
    Number { word: HIDDEN, name: "hidden", on: &[PATH, TEXT, GROUP], since: 1 },
    Number { word: NAME, name: "name", on: &[PATH, TEXT, GROUP], since: 1 },
    Number { word: LOCKED, name: "locked", on: &[PATH, TEXT, GROUP], since: 1 },
    Number { word: PAINT, name: "paint", on: &[FILL, STROKE], since: 1 },
    Number { word: WIDTH, name: "width", on: &[STROKE], since: 1 },
    Number { word: CAP, name: "cap", on: &[STROKE], since: 1 },
    Number { word: JOIN, name: "join", on: &[STROKE], since: 1 },
    Number { word: MITER_LIMIT, name: "miter_limit", on: &[STROKE], since: 1 },
    Number { word: PROFILE, name: "width_profile", on: &[STROKE], since: 1 },
    Number { word: COLOR_VALUE, name: "color", on: &[COLOR], since: 1 },
    Number { word: LIVE_SHAPE, name: "live_shape", on: &[PATH], since: 1 },
    Number { word: TEXT_STORY, name: "text_story", on: &[TEXT], since: 3 },
    Number { word: TEXT_RESULT, name: "text_result", on: &[TEXT], since: 3 },
    Number { word: PLACEMENT, name: "placement", on: &[TEXT, GROUP], since: 3 },
    Number { word: TEXT_FRAME, name: "text_frame", on: &[TEXT], since: 3 },
    Number { word: MEDIA_TABLE, name: "media_table", on: &[TEXT], since: 3 },
    Number { word: STEP_OP, name: "step_op", on: &[STEP], since: 3 },
    Number { word: LINK_TABLE, name: "link_table", on: &[TEXT], since: 3 },
    Number { word: ANCHOR_AFFINE, name: "anchor_affine", on: &[ANCHOR], since: 2 },
    Number { word: CLIP, name: "clip", on: &[PATH, GROUP], since: 3 },
    Number { word: GROUP_OPACITY, name: "group_opacity", on: &[GROUP], since: 3 },
    Number { word: GRADIENT_VALUE, name: "gradient", on: &[GRADIENT], since: 3 },
    Number { word: INK_PROFILE, name: "ink_profile", on: &[STROKE], since: 4 },
];

const SPACES: [RgbSpace; 4] = [RgbSpace::Srgb, RgbSpace::DisplayP3, RgbSpace::AdobeRgb, RgbSpace::ProPhoto];
const CAPS: [Cap; 3] = [Cap::Butt, Cap::Round, Cap::Square];
const JOINS: [Join; 3] = [Join::Miter, Join::Round, Join::Bevel];
fn code<T: PartialEq>(table: &[T], value: &T) -> u8 { table.iter().position(|entry| entry == value).expect("Every value has a wire code") as u8 }
fn coded<T: Copy>(table: &[T], value: &[u8], name: &str) -> DecodeResult<T> {
    match value { [code] => table.get(usize::from(*code)).copied().ok_or_else(|| unsupported(name)), _ => Err(invalid(name)) }
}

pub const MAX_RECORDS: usize = 1 << 20;
pub const MAX_PATH_ANCHORS: usize = 1 << 20;
pub const MAX_PROPERTY_BYTES: usize = 16 << 20;
pub const MAX_CHUNK_BYTES: usize = 64 << 20;
pub const MAX_DEPTH: u32 = 64;
const ANCHOR_BYTES: usize = 3;
const KNOT_BYTES: usize = 6;
const INK_STOP_BYTES: usize = 25;
const UNITS: f64 = 256.;
const MAX_UNITS: i64 = 1 << 31;
const KNOT_START: u8 = 1;
const KNOT_END: u8 = 2;
const KNOT_EVEN: u8 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct DecodedAnchor { pub affine: Affine64, pub unknown: Unknown }

#[derive(Default)]
pub struct Reading {
    pub open: u32,
    pub parent_stack: Vec<bool>,
    pub open_opaque: u32,
    pub slots: usize,
    pub highest: u64,
    pub anchor: Option<DecodedAnchor>,
    pub seen_records: bool,
    pub uses_new_vocab: bool,
    pub max_combined_depth: u32,
    pub chunk_start_open: u32,
    pub chunk_peak: i64,
}
impl Reading {
    pub fn slots(slots: usize) -> Self { Self { slots, ..Self::default() } }
    fn note(&mut self, id: u64) { self.highest = self.highest.max(id); }
    fn note_depth(&mut self, combined: u32) {
        self.max_combined_depth = self.max_combined_depth.max(combined);
        self.chunk_peak = self.chunk_peak.max(i64::from(combined) - i64::from(self.chunk_start_open));
    }
    fn push_parent(&mut self, is_group: bool) {
        self.parent_stack.push(is_group);
        self.open += 1;
        if !is_group { self.open_opaque += 1; }
        self.note_depth(self.open);
    }
    fn pop_parent(&mut self) -> DecodeResult<()> {
        let Some(is_group) = self.parent_stack.pop() else { return Err(invalid("unbalanced end marker")); };
        self.open -= 1;
        if !is_group { self.open_opaque -= 1; }
        Ok(())
    }
}

fn invalid(message: &str) -> DecodeError { DecodeError::Invalid(format!("Invalid vector data: {message}")) }
fn unsupported(message: &str) -> DecodeError { DecodeError::Unsupported(format!("Unsupported vector data: {message}")) }

pub fn put_varuint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 { out.push(value as u8 | 0x80); value >>= 7; }
    out.push(value as u8);
}
struct Bytes<'a> { data: &'a [u8], at: usize }
impl<'a> Bytes<'a> {
    fn new(data: &'a [u8]) -> Self { Self { data, at: 0 } }
    fn done(&self) -> bool { self.at == self.data.len() }
    fn take(&mut self, count: usize) -> DecodeResult<&'a [u8]> {
        let end = self.at.checked_add(count).filter(|end| *end <= self.data.len()).ok_or_else(|| invalid("truncated value"))?;
        let bytes = &self.data[self.at..end];
        self.at = end;
        Ok(bytes)
    }
    fn u8(&mut self) -> DecodeResult<u8> { Ok(self.take(1)?[0]) }
    fn f32(&mut self) -> DecodeResult<f32> { Ok(f32::from_le_bytes(self.take(4)?.try_into().unwrap())) }
    fn finite_f32(&mut self) -> DecodeResult<f32> {
        let value = self.f32()?;
        if value.is_finite() { Ok(if value == 0. { 0. } else { value }) } else { Err(invalid("nonfinite number")) }
    }
    fn f64(&mut self) -> DecodeResult<f64> {
        let value = f64::from_le_bytes(self.take(8)?.try_into().unwrap());
        if value.is_finite() { Ok(if value == 0. { 0. } else { value }) } else { Err(invalid("nonfinite number")) }
    }
    fn varuint(&mut self) -> DecodeResult<u64> {
        let mut value = 0u64;
        for (index, &byte) in self.data[self.at..].iter().enumerate().take(10) {
            value |= u64::from(byte & 0x7f) << (7 * index);
            if byte < 0x80 {
                if byte == 0 && index > 0 { return Err(invalid("noncanonical varuint")); }
                if index == 9 && byte > 1 { return Err(invalid("varuint overflow")); }
                self.at += index + 1;
                return Ok(value);
            }
        }
        Err(invalid(if self.data.len() - self.at < 10 { "truncated value" } else { "varuint overflow" }))
    }
    fn raw_zigzag(&mut self) -> DecodeResult<i64> {
        let value = self.varuint()?;
        Ok((value >> 1) as i64 ^ -((value & 1) as i64))
    }
    fn length(&mut self, maximum: usize) -> DecodeResult<usize> {
        let length = self.varuint()?;
        if length > (self.data.len() - self.at) as u64 { return Err(invalid("length exceeds its container")); }
        if length > maximum as u64 { return Err(unsupported("value exceeds the admitted size")); }
        Ok(length as usize)
    }
}

struct Framed<'a> { kind: u64, id: u64, properties: &'a [u8] }
fn framed_raw<'a>(bytes: &mut Bytes<'a>) -> DecodeResult<Option<Framed<'a>>> {
    let kind = bytes.varuint()?;
    if kind == 0 { return Ok(None); }
    let id = bytes.varuint()?;
    let length = bytes.length(MAX_PROPERTY_BYTES * 4)?;
    Ok(Some(Framed { kind, id, properties: bytes.take(length)? }))
}
fn framed<'a>(bytes: &mut Bytes<'a>, reading: &mut Reading) -> DecodeResult<Option<Framed<'a>>> {
    let frame = framed_raw(bytes)?;
    if let Some(f) = &frame { reading.note(f.id); }
    Ok(frame)
}
struct Fields<'a>(Bytes<'a>);
impl<'a> Iterator for Fields<'a> {
    type Item = (u64, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        if self.0.done() { return None; }
        let tag = self.0.varuint().ok()?;
        let length = self.0.length(MAX_PROPERTY_BYTES).ok()?;
        Some((tag, self.0.take(length).ok()?))
    }
}
fn properties(data: &[u8]) -> DecodeResult<Fields<'_>> {
    let mut bytes = Bytes::new(data);
    let mut previous = None;
    while !bytes.done() {
        let tag = bytes.varuint()?;
        let length = bytes.length(MAX_PROPERTY_BYTES)?;
        bytes.take(length)?;
        if previous.is_some_and(|previous| previous >= tag >> TAG_FLAGS) { return Err(invalid("properties out of order")); }
        if tag >> TAG_FLAGS == INK_PROFILE >> TAG_FLAGS && tag != INK_PROFILE { return Err(invalid("property with altered flags")); }
        previous = Some(tag >> TAG_FLAGS);
    }
    Ok(Fields(Bytes::new(data)))
}

#[cfg(test)]
pub(crate) fn item_words(data: &[u8]) -> DecodeResult<(std::collections::BTreeSet<u64>, std::collections::BTreeSet<u64>)> {
    fn visit(data: &[u8], depth: u32, kinds: &mut std::collections::BTreeSet<u64>, tags: &mut std::collections::BTreeSet<u64>) -> DecodeResult<()> {
        if depth > MAX_DEPTH { return Err(invalid("nesting exceeds the admitted depth")); }
        let mut bytes = Bytes::new(data);
        let mut reading = Reading::default();
        while !bytes.done() {
            if let Some(record) = framed(&mut bytes, &mut reading)? {
                kinds.insert(record.kind);
                for (tag, value) in properties(record.properties)? {
                    tags.insert(tag);
                    if ValueClass::of(tag) == ValueClass::Nested { visit(value, depth + 1, kinds, tags)?; }
                }
            }
        }
        Ok(())
    }
    let (mut kinds, mut tags) = Default::default();
    visit(data, 0, &mut kinds, &mut tags)?;
    Ok((kinds, tags))
}
fn listed(value: &[u8], mut accept: impl FnMut(u64) -> DecodeResult<()>) -> DecodeResult<()> {
    let mut bytes = Bytes::new(value);
    while !bytes.done() { accept(bytes.varuint()?)?; }
    Ok(())
}
fn validate_value(tag: u64, value: &[u8], depth: u32, combined: u32, reading: &mut Reading) -> DecodeResult<()> {
    let mut state = CheckState::default();
    let slots = reading.slots;
    LocalStream { ctx: PaintStreamContext::PathStyle, slots, records: 0, max_slot: None, state: &mut state, reading: Some(reading) }
        .validate_local_value(tag, value, depth, combined, true)
        .map_err(CheckError::into_decode_error)
}
fn validate_frame(data: &[u8], depth: u32, combined: u32, reading: &mut Reading) -> DecodeResult<()> {
    let mut state = CheckState::default();
    let slots = reading.slots;
    LocalStream { ctx: PaintStreamContext::PathStyle, slots, records: 0, max_slot: None, state: &mut state, reading: Some(reading) }
        .validate_local_frame(data, depth, combined, true)
        .map_err(CheckError::into_decode_error)
}
fn opaque(record: &Framed) -> OpaqueRecord { OpaqueRecord { kind: record.kind, id: record.id, properties: record.properties.into() } }
fn unknown_kind(record: &Framed, depth: u32, reading: &mut Reading) -> DecodeResult<OpaqueRecord> {
    validate_frame(record.properties, depth, depth, reading)?;
    if record.kind & KIND_RESERVED != 0 || record.kind & IGNORABLE == 0 { return Err(unsupported("required record kind")); }
    Ok(opaque(record))
}
fn v1_kind_word(word: u64) -> Option<u64> {
    match word >> KIND_FLAGS { 1 => Some(PATH), 2 => Some(FILL), 3 => Some(STROKE), 4 => Some(COLOR), _ => None }
}
fn v1_tag_entry(tag: u64) -> Option<&'static Number> {
    let n = tag >> TAG_FLAGS;
    (1..=14).contains(&n).then(|| &TAGS[(n - 1) as usize])
}
fn check_kind(word: u64) -> DecodeResult<bool> {
    if let Some(known) = v1_kind_word(word) {
        return if known == word { Ok(true) } else { Err(invalid("record kind with altered flags")) };
    }
    Ok(matches!(word, TEXT | CONTENTS | STEP | GROUP | GRADIENT | ANCHOR))
}
fn unknown_property(tag: u64, value: &[u8], owner: u64, depth: u32, reading: &mut Reading, unknown: &mut Vec<UnknownProperty>) -> DecodeResult<()> {
    if let Some(n) = v1_tag_entry(tag) {
        if n.word != tag { return Err(invalid("property with altered flags")); }
        validate_value(tag, value, depth, depth, reading)?;
        if !n.on.contains(&owner) { return Err(unsupported("property on another record kind")); }
    } else if let Some(n) = TAGS.iter().find(|n| n.word == tag) {
        validate_value(tag, value, depth, depth, reading)?;
        if !n.on.contains(&owner) { return Err(unsupported("property on another record kind")); }
    } else {
        validate_value(tag, value, depth, depth, reading)?;
    }
    if tag & TAG_RESERVED != 0 || tag & IGNORABLE == 0 { return Err(unsupported("required property")); }
    unknown.push(UnknownProperty { tag, value: value.into() });
    Ok(())
}
fn finish(unknown: Vec<UnknownProperty>) -> Unknown { (!unknown.is_empty()).then(|| unknown.into()) }
fn flag(value: &[u8]) -> Option<bool> { match value { [0] => Some(false), [1] => Some(true), _ => None } }
fn exact<T>(bytes: Bytes, value: T) -> DecodeResult<T> { if bytes.done() { Ok(value) } else { Err(invalid("value has trailing bytes")) } }

pub(crate) fn decode_geometry_checked(
    value: &[u8],
    empty: CheckError,
    limit: CheckError,
    unsup: CheckError,
    unknown_anchor: Option<CheckError>,
) -> CheckResult<(PathGeometry, usize)> {
    let mut bytes = Bytes::new(value);
    let count = bytes.varuint().map_err(|_| CheckError::invalid(2, "invalid subpath count"))?;
    if count == 0 { return Err(empty); }
    if count > ((value.len() - bytes.at) / 2) as u64 { return Err(CheckError::invalid(3, "subpath count exceeds value")); }
    let zigzag = |bytes: &mut Bytes<'_>, err_msg: &'static str| -> CheckResult<i64> {
        let v = bytes.raw_zigzag().map_err(|_| CheckError::invalid(2, err_msg))?;
        if v.unsigned_abs() >= MAX_UNITS as u64 { return Err(unsup); }
        Ok(v)
    };
    let mut subpaths = Vec::with_capacity(count as usize);
    let mut total = 0usize;
    let mut previous = [0i64; 2];
    for _ in 0..count {
        let anchors = bytes.varuint().map_err(|_| CheckError::invalid(2, "invalid anchor count"))?;
        let flags = bytes.u8().map_err(|_| CheckError::invalid(2, "truncated subpath flags"))?;
        if anchors == 0 { return Err(empty); }
        if anchors > ((value.len() - bytes.at) / ANCHOR_BYTES) as u64 { return Err(CheckError::invalid(3, "anchor count exceeds value")); }
        total += anchors as usize;
        if total > MAX_PATH_ANCHORS { return Err(limit); }
        if flags > 1 { return Err(unsup); }
        let mut list = Vec::with_capacity(anchors as usize);
        for _ in 0..anchors {
            let header = bytes.u8().map_err(|_| CheckError::invalid(2, "truncated anchor header"))?;
            let kind = AnchorKind(header >> 2);
            if kind.0 > 2 && let Some(err) = unknown_anchor { return Err(err); }
            let dx = zigzag(&mut bytes, "invalid anchor delta")?;
            let dy = zigzag(&mut bytes, "invalid anchor delta")?;
            let px = previous[0] + dx;
            let py = previous[1] + dy;
            if px.unsigned_abs() >= MAX_UNITS as u64 || py.unsigned_abs() >= MAX_UNITS as u64 { return Err(unsup); }
            let mut handle = |present: bool| -> CheckResult<Option<[i64; 2]>> {
                if present { Ok(Some([zigzag(&mut bytes, "invalid handle")?, zigzag(&mut bytes, "invalid handle")?])) } else { Ok(None) }
            };
            let incoming = handle(header & 2 != 0)?;
            let outgoing = handle(header & 1 != 0)?.unwrap_or([0; 2]);
            let incoming = incoming.unwrap_or(if kind == AnchorKind::SYMMETRIC { [-outgoing[0], -outgoing[1]] } else { [0; 2] });
            let anchor = Anchor::from_units([px, py, incoming[0], incoming[1], outgoing[0], outgoing[1]], kind).ok_or(unsup)?;
            list.push(anchor);
            previous = [px, py];
        }
        subpaths.push(Subpath::new(&list, flags == 1));
    }
    let geo = PathGeometry::new(subpaths).map_err(|_| empty)?;
    Ok((geo, bytes.at))
}

fn decode_geometry(value: &[u8]) -> DecodeResult<PathGeometry> {
    let (geometry, consumed) = decode_geometry_checked(
        value,
        CheckError::invalid(19, "empty geometry"),
        CheckError::picture(6, "path exceeds anchor limit"),
        CheckError::picture(21, "unsupported geometry"),
        None,
    ).map_err(CheckError::into_decode_error)?;
    if consumed != value.len() { return Err(invalid("value has trailing bytes")); }
    Ok(geometry)
}
fn decode_profile(value: &[u8]) -> DecodeResult<WidthProfile> {
    let mut bytes = Bytes::new(value);
    let count = bytes.varuint()?;
    if count == 0 || count > (value.len() / KNOT_BYTES) as u64 { return Err(invalid("width knot count")); }
    let mut segment = 0u32;
    let mut knots = Vec::with_capacity(count as usize);
    for _ in 0..count {
        segment = u32::try_from(bytes.varuint()?).ok().and_then(|d| segment.checked_add(d)).ok_or_else(|| unsupported("width knot segment"))?;
        let flags = bytes.u8()?;
        if flags & !(KNOT_START | KNOT_END | KNOT_EVEN) != 0 { return Err(unsupported("width knot flags")); }
        let t = match flags & (KNOT_START | KNOT_END) {
            KNOT_START => 0.,
            KNOT_END => 1.,
            0 => bytes.finite_f32()?,
            _ => return Err(invalid("width knot flags")),
        };
        let left = bytes.finite_f32()?;
        let right = if flags & KNOT_EVEN != 0 { left } else { bytes.finite_f32()? };
        knots.push(WidthKnot::new(segment, f64::from(t), f64::from(left), f64::from(right)));
    }
    exact(bytes, ())?;
    WidthProfile::new(knots).map_err(invalid)
}
fn decode_ink_profile(value: &[u8]) -> DecodeResult<InkProfile> {
    let mut bytes = Bytes::new(value);
    let count = bytes.varuint()?;
    if count == 0 || count > ((value.len() - bytes.at) / INK_STOP_BYTES) as u64 { return Err(invalid("ink stop count")); }
    let mut segment = 0u32;
    let mut stops = Vec::with_capacity(count as usize);
    for _ in 0..count {
        segment = u32::try_from(bytes.varuint()?).ok().and_then(|d| segment.checked_add(d)).ok_or_else(|| unsupported("ink stop segment"))?;
        let t = bytes.finite_f32()?;
        let rgba = [bytes.finite_f32()?, bytes.finite_f32()?, bytes.finite_f32()?, bytes.finite_f32()?];
        let flow = bytes.finite_f32()?;
        stops.push(InkStop { segment, t, rgba, flow });
    }
    exact(bytes, ())?;
    InkProfile::new(stops).map_err(invalid)
}
pub(crate) fn decode_color_checked(value: &[u8], alpha_err: CheckError, unsup_err: CheckError) -> CheckResult<RgbColor> {
    let mut bytes = Bytes::new(value);
    let space_code = bytes.u8().map_err(|_| CheckError::invalid(2, "truncated color"))?;
    let form = bytes.u8().map_err(|_| CheckError::invalid(2, "truncated color"))?;
    let mut rgba = [0.0f32; 4];
    for c in &mut rgba { *c = bytes.finite_f32().map_err(|_| CheckError::invalid(2, "invalid color component"))?; }
    if !bytes.done() { return Err(CheckError::invalid(3, "trailing color bytes")); }
    let space = SPACES.get(usize::from(space_code)).copied().ok_or(unsup_err)?;
    if form > 1 { return Err(unsup_err); }
    if !(0.0..=1.0).contains(&rgba[3]) { return Err(alpha_err); }
    let color = if form == 0 { RgbColor::new(space, rgba) } else { RgbColor::from_linear(space, rgba) };
    color.map_err(|_| alpha_err)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaintStreamContext {
    PathStyle,
    TextSteps,
    GroupSteps,
    StoryCharPaint,
    TreatmentPaints,
    ResultPaint,
}

impl PaintStreamContext {
    fn is_story(self) -> bool { matches!(self, Self::StoryCharPaint | Self::TreatmentPaints) }
    fn is_local(self) -> bool { matches!(self, Self::StoryCharPaint | Self::TreatmentPaints | Self::ResultPaint) }
    fn allow_profile(self) -> bool { self == Self::PathStyle }
    fn allow_contents(self) -> bool { matches!(self, Self::TextSteps | Self::GroupSteps | Self::TreatmentPaints) }
    fn allow_steps(self) -> bool { matches!(self, Self::TextSteps | Self::GroupSteps) }
    fn allowed_gradient_boxes(self) -> u8 {
        match self {
            Self::PathStyle | Self::GroupSteps | Self::StoryCharPaint => 0b11111,
            Self::TreatmentPaints => 0b11101,
            Self::TextSteps | Self::ResultPaint => 0b11000,
        }
    }
    fn bad_outcome(self) -> CheckOutcome {
        if self.is_story() { CheckOutcome::Settled } else { CheckOutcome::Picture }
    }
}

fn decode_err_to_check(error: DecodeError, unsupported_outcome: CheckOutcome, unsupported_rule: u8) -> CheckError {
    match error {
        DecodeError::Invalid(_) => CheckError::invalid(2, "invalid vector encoding"),
        _ => CheckError { outcome: unsupported_outcome, rule: unsupported_rule, message: "unsupported vector value" },
    }
}

struct LocalStream<'a, 'r> {
    ctx: PaintStreamContext,
    slots: usize,
    records: usize,
    max_slot: Option<u64>,
    state: &'a mut CheckState,
    reading: Option<&'r mut Reading>,
}

impl LocalStream<'_, '_> {
    fn note_id(&mut self, id: u64) { if let Some(r) = self.reading.as_deref_mut() { r.note(id); } }
    fn note_new_vocab(&mut self) { if let Some(r) = self.reading.as_deref_mut() { r.uses_new_vocab = true; } }
    fn note_depth(&mut self, combined: u32) -> CheckResult<()> {
        if let Some(r) = self.reading.as_deref_mut() { r.note_depth(combined); }
        if self.ctx != PaintStreamContext::PathStyle && combined > MAX_DEPTH {
            return Err(CheckError::picture(6, "vector nesting depth exceeded"));
        }
        Ok(())
    }
    fn validate_local_value(&mut self, tag: u64, value: &[u8], depth: u32, combined: u32, ignorable_owner: bool) -> CheckResult<()> {
        match ValueClass::of(tag) {
            ValueClass::Nested => self.validate_local_stream(value, depth + 1, combined + 1, ignorable_owner),
            ValueClass::Items => {
                listed(value, |id| if id == 0 { Err(invalid("item identity")) } else { self.note_id(id); Ok(()) })
                    .map_err(|e| decode_err_to_check(e, self.ctx.bad_outcome(), 66))?;
                if self.ctx.is_local() && !ignorable_owner {
                    return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 66, message: "Items class forbidden in local paint" });
                }
                Ok(())
            }
            ValueClass::Slots => {
                let mut out_of_range = false;
                listed(value, |index| {
                    self.max_slot = self.max_slot.max(Some(index));
                    if index >= self.slots as u64 { out_of_range = true; }
                    Ok(())
                }).map_err(|e| decode_err_to_check(e, self.ctx.bad_outcome(), 15))?;
                if out_of_range {
                    if self.ctx.is_story() {
                        return Err(CheckError::settled(30, "media index outside V19"));
                    }
                    return Err(CheckError::invalid(if self.ctx == PaintStreamContext::ResultPaint { 50 } else { 15 }, "slot index out of range"));
                }
                Ok(())
            }
            ValueClass::Data => Ok(()),
        }
    }
    fn validate_local_frame(&mut self, data: &[u8], depth: u32, combined: u32, ignorable_owner: bool) -> CheckResult<()> {
        self.note_depth(combined)?;
        if depth > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        let fields = properties(data).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))?;
        for (tag, value) in fields {
            self.validate_local_value(tag, value, depth, combined, ignorable_owner)?;
        }
        Ok(())
    }
    fn validate_local_stream(&mut self, data: &[u8], depth: u32, combined: u32, ignorable_owner: bool) -> CheckResult<()> {
        self.note_depth(combined)?;
        if depth > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        let mut bytes = Bytes::new(data);
        let mut open = 0u32;
        while !bytes.done() {
            if self.ctx != PaintStreamContext::PathStyle {
                self.records += 1;
                if self.records > MAX_RECORDS { return Err(CheckError::picture(6, "paint stream record limit exceeded")); }
            }
            match framed_raw(&mut bytes).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                None => open = open.checked_sub(1).ok_or_else(|| CheckError::invalid(3, "unbalanced end marker"))?,
                Some(record) => {
                    self.note_id(record.id);
                    let next_depth = if self.ctx == PaintStreamContext::PathStyle { depth } else { depth + open };
                    self.validate_local_frame(record.properties, next_depth, combined + open, ignorable_owner)?;
                    if record.kind & KIND_PARENT != 0 {
                        open += 1;
                        self.note_depth(combined + open)?;
                        if open > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
                    }
                }
            }
        }
        if open == 0 { Ok(()) } else { Err(CheckError::invalid(3, "unbalanced end marker")) }
    }
    fn handle_unknown_prop(&mut self, tag: u64, value: &[u8], depth: u32, combined: u32, unknown: &mut Vec<UnknownProperty>) -> CheckResult<()> {
        if let Some(n) = v1_tag_entry(tag) {
            if n.word != tag { return Err(CheckError::invalid(4, "property with altered flags")); }
            self.validate_local_value(tag, value, depth, combined, false)?;
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 18, message: "known property on wrong owner" });
        }
        if TAGS.iter().any(|n| n.word == tag) {
            self.validate_local_value(tag, value, depth, combined, false)?;
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 18, message: "known property on wrong owner" });
        }
        let ignorable = tag & TAG_RESERVED == 0 && tag & IGNORABLE != 0;
        self.validate_local_value(tag, value, depth, combined, ignorable)?;
        if !ignorable {
            let rule = if self.ctx.is_story() { 8 } else if self.ctx == PaintStreamContext::ResultPaint { 56 } else { 11 };
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule, message: "required unknown property" });
        }
        if self.ctx.is_story() { return Err(CheckError::settled(8, "unknown property in S paint")); }
        self.state.record(CheckError::ignore(if self.ctx == PaintStreamContext::ResultPaint { 9 } else { 12 }, "ignorable vector property"));
        unknown.push(UnknownProperty { tag, value: value.into() });
        Ok(())
    }
    fn decode_local_paint(&mut self, value: &[u8], depth: u32, combined: u32) -> CheckResult<Paint> {
        self.note_depth(combined)?;
        if depth > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        let mut bytes = Bytes::new(value);
        if self.ctx != PaintStreamContext::PathStyle {
            self.records += 1;
            if self.records > MAX_RECORDS { return Err(CheckError::picture(6, "paint stream record limit exceeded")); }
        }
        let record = framed_raw(&mut bytes).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))?
            .ok_or_else(|| CheckError::invalid(19, "paint requires a record"))?;
        if !bytes.done() { return Err(CheckError::invalid(3, "V7 paint has trailing bytes")); }
        self.note_id(record.id);
        if let Some(known) = v1_kind_word(record.kind) && known != record.kind {
            return Err(CheckError::invalid(4, "record kind with altered flags"));
        }
        if record.kind == COLOR {
            if record.id != 0 && self.ctx != PaintStreamContext::PathStyle {
                return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 24, message: "color must be anonymous" });
            }
            let (mut color, mut unknown) = (None, Vec::new());
            let alpha_err = if self.ctx.is_local() { CheckError { outcome: self.ctx.bad_outcome(), rule: 66, message: "color alpha out of range" } } else { CheckError::invalid(19, "color alpha out of range") };
            let unsup_err = CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported color" };
            for (tag, val) in properties(record.properties).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                if tag == COLOR_VALUE { color = Some(decode_color_checked(val, alpha_err, unsup_err)?); }
                else { self.handle_unknown_prop(tag, val, depth, combined, &mut unknown)?; }
            }
            let Some(color) = color else {
                return Err(if self.ctx.is_local() { CheckError { outcome: self.ctx.bad_outcome(), rule: 66, message: "color paint requires V13" } } else { CheckError::invalid(19, "color paint requires V13") });
            };
            return Ok(Paint::Color { color, unknown: finish(unknown) });
        }
        if record.kind == GRADIENT {
            self.note_new_vocab();
            if record.id != 0 { return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 24, message: "gradient must be anonymous" }); }
            let (mut grad, mut unknown) = (None, Vec::new());
            for (tag, val) in properties(record.properties).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                if tag == GRADIENT_VALUE {
                    grad = Some(text_wire::decode_gradient(val, self.ctx.allowed_gradient_boxes(), self.ctx.bad_outcome())?);
                } else { self.handle_unknown_prop(tag, val, depth, combined, &mut unknown)?; }
            }
            let gradient = grad.ok_or_else(|| CheckError { outcome: self.ctx.bad_outcome(), rule: 24, message: "gradient requires V27" })?;
            return Ok(Paint::Gradient { gradient: Arc::new(gradient), unknown: finish(unknown) });
        }
        if v1_kind_word(record.kind).is_some() || matches!(record.kind, TEXT | CONTENTS | STEP | GROUP | ANCHOR) {
            self.validate_local_frame(record.properties, depth, combined, false)?;
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 18, message: "wrong record kind in V7" });
        }
        let ignorable = record.kind & KIND_RESERVED == 0 && record.kind & IGNORABLE != 0;
        self.validate_local_frame(record.properties, depth, combined, ignorable)?;
        if !ignorable {
            let rule = if self.ctx.is_story() { 8 } else if self.ctx == PaintStreamContext::ResultPaint { 56 } else { 11 };
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule, message: "required unknown paint record" });
        }
        if self.ctx.is_story() { return Err(CheckError::settled(8, "unknown paint record in S")); }
        self.state.record(CheckError::ignore(if self.ctx == PaintStreamContext::ResultPaint { 9 } else { 12 }, "ignorable paint record"));
        Ok(Paint::Opaque(opaque(&record)))
    }
    fn decode_paint_entry(&mut self, record: &Framed, depth: u32, combined: u32) -> CheckResult<PaintEntry> {
        self.note_depth(combined)?;
        if depth > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        if let Some(known) = v1_kind_word(record.kind) && known != record.kind {
            return Err(CheckError::invalid(4, "record kind with altered flags"));
        }
        if record.kind == FILL || record.kind == STROKE {
            if record.id != 0 && self.ctx != PaintStreamContext::PathStyle {
                return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 24, message: "paint entry must be anonymous" });
            }
            let mut paint = None;
            let mut stroke = Stroke::new(Paint::color(RgbColor::BLACK), Stroke::DEFAULT_WIDTH);
            let mut unknown = Vec::new();
            for (tag, val) in properties(record.properties).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                match tag {
                    PAINT => paint = Some(self.decode_local_paint(val, depth + 1, combined + 1)?),
                    WIDTH if record.kind == STROKE => stroke.width = width(val).map_err(|e| match e {
                        DecodeError::Invalid(_) => CheckError::invalid(19, "invalid stroke width"),
                        _ => CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported stroke width" },
                    })?,
                    CAP if record.kind == STROKE => stroke.cap = coded(&CAPS, val, "cap").map_err(|e| match e {
                        DecodeError::Invalid(_) => CheckError::invalid(19, "invalid stroke cap"),
                        _ => CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported stroke cap" },
                    })?,
                    JOIN if record.kind == STROKE => stroke.join = coded(&JOINS, val, "join").map_err(|e| match e {
                        DecodeError::Invalid(_) => CheckError::invalid(19, "invalid stroke join"),
                        _ => CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported stroke join" },
                    })?,
                    MITER_LIMIT if record.kind == STROKE => match exact_f64(val) {
                        Ok(m) if m >= 1.0 => stroke.miter_limit = m,
                        Ok(_) if self.ctx.is_local() => return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 66, message: "miter limit below 1" }),
                        Ok(_) => return Err(CheckError::invalid(19, "miter limit below 1")),
                        Err(_) => return Err(CheckError::invalid(2, "invalid miter limit")),
                    },
                    PROFILE if record.kind == STROKE && self.ctx.allow_profile() => stroke.profile = Some(Arc::new(decode_profile(val).map_err(|e| match e {
                        DecodeError::Invalid(_) => CheckError::invalid(19, "invalid width profile"),
                        _ => CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported width profile" },
                    })?)),
                    INK_PROFILE if record.kind == STROKE && self.ctx.allow_profile() => {
                        self.note_new_vocab();
                        stroke.ink_profile = Some(Arc::new(decode_ink_profile(val).map_err(|e| match e {
                            DecodeError::Invalid(_) => CheckError::invalid(19, "invalid ink profile"),
                            _ => CheckError { outcome: self.ctx.bad_outcome(), rule: 21, message: "unsupported ink profile" },
                        })?));
                    }
                    _ => self.handle_unknown_prop(tag, val, depth, combined, &mut unknown)?,
                }
            }
            let Some(paint) = paint else {
                return Err(if self.ctx.is_local() { CheckError { outcome: self.ctx.bad_outcome(), rule: 66, message: "paint entry requires V7" } } else { CheckError::invalid(19, "paint entry requires V7") });
            };
            if record.kind == FILL { return Ok(PaintEntry::Fill(Fill { paint, unknown: finish(unknown) })); }
            stroke.paint = paint;
            stroke.unknown = finish(unknown);
            return Ok(PaintEntry::Stroke(stroke));
        }
        if v1_kind_word(record.kind).is_some() || matches!(record.kind, TEXT | CONTENTS | STEP | GROUP | GRADIENT | ANCHOR) {
            self.validate_local_frame(record.properties, depth, combined, false)?;
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 18, message: "wrong record kind in paint stream" });
        }
        let ignorable = record.kind & KIND_RESERVED == 0 && record.kind & IGNORABLE != 0;
        self.validate_local_frame(record.properties, depth, combined, ignorable)?;
        if !ignorable {
            let rule = if self.ctx.is_story() { 8 } else if self.ctx == PaintStreamContext::ResultPaint { 56 } else { 11 };
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule, message: "required unknown paint entry" });
        }
        if self.ctx.is_story() { return Err(CheckError::settled(8, "unknown paint entry in S")); }
        self.state.record(CheckError::ignore(if self.ctx == PaintStreamContext::ResultPaint { 9 } else { 12 }, "ignorable paint entry"));
        Ok(PaintEntry::Opaque(opaque(record)))
    }
    fn decode_step_entry(&mut self, record: &Framed, depth: u32, combined: u32) -> CheckResult<StepEntry> {
        if record.kind == CONTENTS {
            if record.id != 0 { return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 24, message: "K6 must be anonymous" }); }
            let mut unknown = Vec::new();
            for (tag, val) in properties(record.properties).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                self.handle_unknown_prop(tag, val, depth, combined, &mut unknown)?;
            }
            return Ok(StepEntry::Contents { unknown: finish(unknown) });
        }
        if record.kind == STEP && self.ctx.allow_steps() {
            if record.id != 0 { return Err(CheckError::picture(24, "K7 must be anonymous")); }
            let (mut op, mut unknown) = (None, Vec::new());
            for (tag, val) in properties(record.properties).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                if tag == STEP_OP { op = Some(text_wire::decode_step_op(val)?); }
                else { self.handle_unknown_prop(tag, val, depth, combined, &mut unknown)?; }
            }
            let op = op.ok_or_else(|| CheckError::picture(24, "K7 requires V21"))?;
            return Ok(StepEntry::Map { op: Arc::new(op), unknown: finish(unknown) });
        }
        self.decode_paint_entry(record, depth, combined).map(StepEntry::Paint)
    }
    fn decode_entries<T>(
        &mut self,
        data: &[u8],
        depth: u32,
        mut decode_one: impl FnMut(&mut Self, &Framed, u32, u32) -> CheckResult<T>,
        mut wrap_opaque: impl FnMut(OpaqueRecord) -> T,
        mut is_contents: impl FnMut(&T) -> bool,
    ) -> CheckResult<(Vec<T>, Option<u64>)> {
        self.note_depth(depth)?;
        if depth > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        let mut bytes = Bytes::new(data);
        let mut entries = Vec::new();
        let mut open = 0u32;
        let mut open_ignorable = false;
        let mut contents = 0usize;
        while !bytes.done() {
            if self.ctx != PaintStreamContext::PathStyle {
                self.records += 1;
                if self.records > MAX_RECORDS { return Err(CheckError::picture(6, "paint stream record limit exceeded")); }
            }
            match framed_raw(&mut bytes).map_err(|e| decode_err_to_check(e, CheckOutcome::Picture, 6))? {
                None => {
                    open = open.checked_sub(1).ok_or_else(|| CheckError::invalid(3, "unbalanced end marker"))?;
                    if open == 0 { open_ignorable = false; }
                    entries.push(wrap_opaque(OpaqueRecord { kind: 0, id: 0, properties: Arc::from([]) }));
                }
                Some(record) if open > 0 => {
                    self.note_id(record.id);
                    let frame_depth = if self.ctx == PaintStreamContext::PathStyle { depth } else { depth + open };
                    self.validate_local_frame(record.properties, frame_depth, depth + open, open_ignorable)?;
                    if record.kind & KIND_PARENT != 0 { open += 1; }
                    entries.push(wrap_opaque(opaque(&record)));
                }
                Some(record) => {
                    self.note_id(record.id);
                    let entry = decode_one(self, &record, depth, depth)?;
                    if is_contents(&entry) { contents += 1; }
                    if record.kind & KIND_PARENT != 0 {
                        open += 1;
                        open_ignorable = record.kind & KIND_RESERVED == 0 && record.kind & IGNORABLE != 0 && v1_kind_word(record.kind).is_none();
                    }
                    entries.push(entry);
                }
            }
            self.note_depth(depth + open)?;
            if open > MAX_DEPTH { return Err(CheckError::picture(6, "vector nesting depth exceeded")); }
        }
        if open != 0 { return Err(CheckError::invalid(3, "unbalanced end marker")); }
        if self.ctx.allow_contents() && contents != 1 {
            return Err(CheckError { outcome: self.ctx.bad_outcome(), rule: 18, message: "steps require exactly one K6 Contents" });
        }
        Ok((entries, self.max_slot))
    }
}

pub(crate) fn decode_paint_stream(data: &[u8], depth: u32, ctx: PaintStreamContext, slots: usize, state: &mut CheckState) -> CheckResult<(Style, Option<u64>)> {
    let mut local = LocalStream { ctx, slots, records: 0, max_slot: None, state, reading: None };
    let (entries, max_slot) = local.decode_entries(data, depth, |l, r, d, c| l.decode_paint_entry(r, d, c), PaintEntry::Opaque, |_| false)?;
    Ok((Style::new(entries), max_slot))
}

pub(crate) fn decode_step_stream(data: &[u8], depth: u32, ctx: PaintStreamContext, slots: usize, state: &mut CheckState) -> CheckResult<(StepList, Option<u64>)> {
    let mut local = LocalStream { ctx, slots, records: 0, max_slot: None, state, reading: None };
    let (entries, max_slot) = local.decode_entries(data, depth, |l, r, d, c| l.decode_step_entry(r, d, c), |o| StepEntry::Paint(PaintEntry::Opaque(o)), |e| matches!(e, StepEntry::Contents { .. }))?;
    Ok((StepList::new(entries), max_slot))
}

fn exact_f64(value: &[u8]) -> DecodeResult<f64> { let mut bytes = Bytes::new(value); let v = bytes.f64()?; exact(bytes, v) }
fn width(value: &[u8]) -> DecodeResult<f64> {
    let mut bytes = Bytes::new(value);
    let units = bytes.varuint()?;
    if units >= MAX_UNITS as u64 { return Err(unsupported("stroke width exceeds the admitted range")); }
    exact(bytes, units as f64 / UNITS)
}
fn decode_style(value: &[u8], depth: u32, reading: &mut Reading) -> DecodeResult<Style> {
    let slots = reading.slots;
    let mut state = CheckState::default();
    let mut local = LocalStream { ctx: PaintStreamContext::PathStyle, slots, records: 0, max_slot: None, state: &mut state, reading: Some(reading) };
    let (entries, _) = local.decode_entries(value, depth, |l, r, d, c| l.decode_paint_entry(r, d, c), PaintEntry::Opaque, |_| false)
        .map_err(CheckError::into_decode_error)?;
    Ok(Style::new(entries))
}
fn decode_outer_steps(value: &[u8], depth: u32, ctx: PaintStreamContext, reading: &mut Reading) -> DecodeResult<StepList> {
    let slots = reading.slots;
    let mut state = CheckState::default();
    let mut local = LocalStream { ctx, slots, records: 0, max_slot: None, state: &mut state, reading: Some(reading) };
    let (entries, _) = local.decode_entries(value, depth, |l, r, d, c| l.decode_step_entry(r, d, c), |o| StepEntry::Paint(PaintEntry::Opaque(o)), |e| matches!(e, StepEntry::Contents { .. }))
        .map_err(CheckError::into_decode_error)?;
    Ok(StepList::new(entries))
}
fn decode_placement(value: &[u8]) -> DecodeResult<Affine64> {
    if value.len() != 48 { return Err(invalid("placement affine length")); }
    let mut bytes = Bytes::new(value);
    let mut v = [0.; 6];
    for slot in &mut v { *slot = bytes.f64()?; }
    let m = Affine64(v);
    if !check_invertible(m) { return Err(unsupported("placement affine is singular")); }
    m.validate().map_err(|_| unsupported("placement affine exceeds support"))?;
    Ok(m)
}
fn decode_clip(value: &[u8]) -> DecodeResult<(PathGeometry, FillRule)> {
    let mut w = text_wire::WireReader::new(value);
    let geo = w.geometry_prefix(CheckError::picture(66, "empty V25 clip"), CheckError::picture(6, "V25 anchor limit"), CheckError::picture(21, "unsupported V25 geometry"), None)
        .map_err(CheckError::into_decode_error)?;
    let rule = w.rule(CheckOutcome::Picture, 21).map_err(CheckError::into_decode_error)?;
    w.finish().map_err(CheckError::into_decode_error)?;
    if !geo.subpaths().iter().all(|s| s.closed) { return Err(unsupported("V25 clip must be closed")); }
    Ok((geo, rule))
}
fn decode_path(record: &Framed, depth: u32, reading: &mut Reading) -> DecodeResult<PathItem> {
    if record.id == 0 { return Err(invalid("path identity")); }
    let (mut geometry, mut style, mut clip) = (None, None, None);
    let (mut fill_rule, mut hidden, mut locked, mut name) = (FillRule::NonZero, false, false, None);
    let mut unknown = Vec::new();
    let (mut shape, mut balloon) = (None, None);
    for (tag, value) in properties(record.properties)? {
        match tag {
            GEOMETRY => geometry = Some(decode_geometry(value)?),
            FILL_RULE => fill_rule = match value { [0] => FillRule::NonZero, [1] => FillRule::EvenOdd, [_] => return Err(unsupported("fill rule")), _ => return Err(invalid("fill rule")) },
            STYLE => style = Some(Arc::new(decode_style(value, depth + 1, reading)?)),
            HIDDEN => hidden = flag(value).ok_or_else(|| invalid("hidden flag"))?,
            NAME => match std::str::from_utf8(value) {
                Ok(text) if text.len() <= crate::authored::MAX_NAME_BYTES => name = Some(text.into()),
                _ => unknown.push(UnknownProperty { tag, value: value.into() }),
            },
            LOCKED => match flag(value) { Some(value) => locked = value, None => unknown.push(UnknownProperty { tag, value: value.into() }) },
            LIVE_SHAPE if value.first() == Some(&5) => match super::text_frame::decode_balloon(value) {
                Some(recipe) => balloon = Some((recipe, value)),
                None => unknown.push(UnknownProperty { tag, value: value.into() }),
            },
            LIVE_SHAPE => match decode_shape(value) { Some(recipe) => shape = Some((recipe, value)), None => unknown.push(UnknownProperty { tag, value: value.into() }) },
            CLIP => { reading.uses_new_vocab = true; clip = Some(Arc::new(decode_clip(value)?)); }
            _ => unknown_property(tag, value, PATH, depth, reading, &mut unknown)?,
        }
    }
    let mut path = PathItem::new(ItemId(record.id), Arc::new(geometry.ok_or_else(|| invalid("path requires geometry"))?), style.unwrap_or_default());
    (path.fill_rule, path.hidden, path.locked, path.name, path.clip) = (fill_rule, hidden, locked, name, clip);
    let print = (shape.is_some() || balloon.is_some()).then(|| fingerprint(&path));
    if let Some(((recipe, p), raw)) = shape {
        if Some(p) == print { path.shape = Some(Arc::new(recipe)); }
        else { unknown.push(UnknownProperty { tag: LIVE_SHAPE, value: raw.into() }); }
    }
    if let Some(((recipe, p), raw)) = balloon {
        if Some(p) == print { path.balloon = Some(Arc::new(recipe)); }
        else { unknown.push(UnknownProperty { tag: LIVE_SHAPE, value: raw.into() }); }
    }
    path.unknown = finish(unknown);
    path.validate().map_err(invalid)?;
    Ok(path)
}
fn decode_slot_list(value: &[u8], limit: usize, max_count: usize) -> DecodeResult<Vec<usize>> {
    let mut out = Vec::new();
    listed(value, |index| {
        if index >= limit as u64 { return Err(invalid("slot index out of range")); }
        if out.len() >= max_count { return Err(unsupported("slot table exceeds admission")); }
        out.push(index as usize);
        Ok(())
    })?;
    Ok(out)
}
fn decode_text(record: &Framed, depth: u32, reading: &mut Reading) -> DecodeResult<TextItem> {
    if record.id == 0 { return Err(invalid("text identity")); }
    reading.uses_new_vocab = true;
    let (mut story_slot, mut result_slot, mut frame_bytes, mut steps) = (None, None, None, None);
    let (mut hidden, mut locked, mut name, mut placement) = (false, false, None, Affine64::default());
    let (mut media, mut links, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    for (tag, value) in properties(record.properties)? {
        match tag {
            STYLE => steps = Some(Arc::new(decode_outer_steps(value, depth + 1, PaintStreamContext::TextSteps, reading)?)),
            HIDDEN => hidden = flag(value).ok_or_else(|| invalid("hidden flag"))?,
            NAME => match std::str::from_utf8(value) {
                Ok(text) if text.len() <= crate::authored::MAX_NAME_BYTES => name = Some(text.into()),
                _ => unknown.push(UnknownProperty { tag, value: value.into() }),
            },
            LOCKED => match flag(value) { Some(v) => locked = v, None => unknown.push(UnknownProperty { tag, value: value.into() }) },
            TEXT_STORY => {
                let slots = decode_slot_list(value, reading.slots, MAX_LIST)?;
                story_slot = if slots.len() == 1 { Some(slots[0]) } else { return Err(unsupported("V15 requires one slot")); };
            }
            TEXT_RESULT => {
                let slots = decode_slot_list(value, reading.slots, MAX_LIST)?;
                result_slot = if slots.len() == 1 { Some(slots[0]) } else { return Err(unsupported("V16 requires one slot")); };
            }
            PLACEMENT => placement = decode_placement(value)?,
            TEXT_FRAME => {
                if value.len() > MAX_FRAME_BYTES { return Err(unsupported("V18 frame exceeds 16 MiB")); }
                frame_bytes = Some(Arc::<[u8]>::from(value));
            }
            MEDIA_TABLE => media = decode_slot_list(value, reading.slots, MAX_LIST)?,
            LINK_TABLE => listed(value, |id| {
                if id == 0 { return Err(invalid("zero V22 item identity")); }
                reading.note(id);
                if links.len() >= MAX_LIST { return Err(unsupported("V22 exceeds admission")); }
                links.push(ItemId(id));
                Ok(())
            })?,
            _ => unknown_property(tag, value, TEXT, depth, reading, &mut unknown)?,
        }
    }
    let (Some(story_slot), Some(result_slot), Some(frame_bytes)) = (story_slot, result_slot, frame_bytes) else {
        return Err(unsupported("K5 Text requires V15, V16 and V18"));
    };
    let mut text = TextItem::new(ItemId(record.id), story_slot, result_slot, frame_bytes);
    (text.steps, text.hidden, text.locked, text.name, text.placement) = (steps, hidden, locked, name, placement);
    (text.media, text.links, text.unknown) = (media.into(), links.into(), finish(unknown));
    Ok(text)
}
fn decode_group(record: &Framed, depth: u32, reading: &mut Reading) -> DecodeResult<GroupItem> {
    if record.id == 0 { return Err(invalid("group identity")); }
    reading.uses_new_vocab = true;
    let mut group = GroupItem::new(ItemId(record.id));
    let mut unknown = Vec::new();
    for (tag, value) in properties(record.properties)? {
        match tag {
            STYLE => group.steps = Some(Arc::new(decode_outer_steps(value, depth + 1, PaintStreamContext::GroupSteps, reading)?)),
            HIDDEN => group.hidden = flag(value).ok_or_else(|| invalid("hidden flag"))?,
            NAME => match std::str::from_utf8(value) {
                Ok(text) if text.len() <= crate::authored::MAX_NAME_BYTES => group.name = Some(text.into()),
                _ => unknown.push(UnknownProperty { tag, value: value.into() }),
            },
            LOCKED => match flag(value) { Some(v) => group.locked = v, None => unknown.push(UnknownProperty { tag, value: value.into() }) },
            PLACEMENT => group.placement = decode_placement(value)?,
            CLIP => group.clip = Some(Arc::new(decode_clip(value)?)),
            GROUP_OPACITY => {
                let v = exact_f64(value)?;
                if !(0.0..=1.0).contains(&v) { return Err(unsupported("V26 opacity out of range")); }
                group.opacity = v;
            }
            _ => unknown_property(tag, value, GROUP, depth, reading, &mut unknown)?,
        }
    }
    group.unknown = finish(unknown);
    Ok(group)
}

fn decode_anchor(record: &Framed, reading: &mut Reading) -> DecodeResult<DecodedAnchor> {
    if record.id != 0 { return Err(invalid("anchor identity")); }
    let mut affine = None;
    let mut unknown = Vec::new();
    for (tag, value) in properties(record.properties)? {
        if tag == ANCHOR_AFFINE {
            if value.len() != 48 { return Err(invalid("anchor affine")); }
            let mut bytes = Bytes::new(value);
            let mut values = [0.; 6];
            for slot in &mut values { *slot = bytes.f64()?; }
            let matrix = Affine64(values);
            matrix.validate().map_err(|e| match e {
                Affine64Error::Invalid(reason) => invalid(reason),
                Affine64Error::Unsupported(reason) => unsupported(reason),
            })?;
            affine = Some(matrix);
        } else {
            unknown_property(tag, value, ANCHOR, 0, reading, &mut unknown)?;
        }
    }
    Ok(DecodedAnchor { affine: affine.ok_or_else(|| invalid("anchor requires an affine"))?, unknown: finish(unknown) })
}

pub fn decode_chunk(data: &[u8], expected: usize, reading: &mut Reading) -> DecodeResult<VectorChunk> {
    if expected == 0 || expected > CHUNK_RECORDS { return Err(invalid("chunk record count")); }
    reading.chunk_start_open = reading.open;
    reading.chunk_peak = 0;
    let mut bytes = Bytes::new(data);
    let mut records = Vec::with_capacity(expected);
    let mut count = 0usize;
    while !bytes.done() {
        if count == expected { return Err(invalid("chunk holds more records than declared")); }
        let first = !reading.seen_records;
        reading.seen_records = true;
        count += 1;
        let record = match framed(&mut bytes, reading)? {
            None => { reading.pop_parent()?; Some(Record::End) }
            Some(record) if reading.open_opaque > 0 => {
                validate_frame(record.properties, reading.open, reading.open, reading)?;
                if record.kind & KIND_PARENT != 0 { reading.push_parent(false); }
                Some(Record::Opaque(opaque(&record)))
            }
            Some(record) => {
                let depth = reading.open;
                let (decoded, is_group) = if check_kind(record.kind)? {
                    match record.kind {
                        ANCHOR => {
                            if !first || reading.anchor.is_some() { return Err(invalid("anchor must be the first record")); }
                            reading.anchor = Some(decode_anchor(&record, reading)?);
                            (None, false)
                        }
                        PATH => (Some(Record::Path(decode_path(&record, depth, reading)?)), false),
                        TEXT => (Some(Record::Text(Box::new(decode_text(&record, depth, reading)?))), false),
                        GROUP => (Some(Record::Group(decode_group(&record, depth, reading)?)), true),
                        _ => return Err(unsupported("record kind in an item list")),
                    }
                } else {
                    (Some(Record::Opaque(unknown_kind(&record, depth, reading)?)), false)
                };
                if record.kind & KIND_PARENT != 0 { reading.push_parent(is_group); }
                decoded
            }
        };
        if reading.open > MAX_DEPTH || (reading.uses_new_vocab && reading.max_combined_depth > MAX_DEPTH) {
            return Err(unsupported("nesting exceeds the admitted depth"));
        }
        if let Some(record) = record { records.push(record); }
    }
    if count != expected { return Err(invalid("chunk holds fewer records than declared")); }
    Ok(VectorChunk::from_decoded(records, reading.chunk_peak))
}
pub fn decode_object(chunks: &[(&[u8], usize)], reading: &mut Reading) -> DecodeResult<Vec<VectorChunk>> {
    let mut total = 0usize;
    let mut ids = IdSet::with_hasher(IdBuild::default());
    let decoded = chunks.iter().map(|(data, count)| {
        total = total.saturating_add(*count);
        if total > MAX_RECORDS + usize::from(reading.anchor.is_some() || !reading.seen_records) {
            return Err(unsupported("vector object exceeds the admitted record count"));
        }
        let chunk = decode_chunk(data, *count, reading)?;
        if total > MAX_RECORDS + usize::from(reading.anchor.is_some()) {
            return Err(unsupported("vector object exceeds the admitted record count"));
        }
        for id in chunk.records().iter().filter_map(Record::id) {
            if !ids.insert(id) { return Err(invalid("duplicate item identity")); }
        }
        Ok(chunk)
    }).collect::<DecodeResult<Vec<_>>>()?;
    if reading.open != 0 { return Err(invalid("unbalanced end marker")); }
    for chunk in &decoded {
        if chunk.summary().has_text_links {
            for rec in chunk.records() {
                if let Record::Text(t) = rec && t.links.iter().any(|id| !ids.contains(id)) {
                    return Err(invalid("Text V22 link names an absent item"));
                }
            }
        }
    }
    Ok(decoded)
}

fn put_property(out: &mut Vec<u8>, tag: u64, value: &[u8]) {
    put_varuint(out, tag);
    put_varuint(out, value.len() as u64);
    out.extend_from_slice(value);
}
fn put_record(out: &mut Vec<u8>, kind: u64, id: u64, properties: &[u8]) {
    put_varuint(out, kind);
    if kind == 0 { return; }
    put_varuint(out, id);
    put_varuint(out, properties.len() as u64);
    out.extend_from_slice(properties);
}
pub fn put_zigzag(out: &mut Vec<u8>, value: i64) { put_varuint(out, ((value << 1) ^ (value >> 63)) as u64); }
struct Properties { list: Vec<(u64, Vec<u8>)> }
impl Properties {
    fn new() -> Self { Self { list: Vec::new() } }
    fn put(&mut self, tag: u64, value: Vec<u8>) { self.list.push((tag, value)); }
    fn unknown(&mut self, unknown: &Unknown) { for p in unknown.iter().flat_map(|u| u.iter()) { self.list.push((p.tag, p.value.to_vec())); } }
    fn bytes(mut self) -> Vec<u8> {
        self.list.sort_by_key(|(tag, _)| tag >> TAG_FLAGS);
        let mut out = Vec::new();
        for (tag, value) in &self.list { put_property(&mut out, *tag, value); }
        out
    }
}
pub fn encode_geometry(geometry: &PathGeometry) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + geometry.anchor_count() * ANCHOR_BYTES * 3);
    put_varuint(&mut out, geometry.subpaths().len() as u64);
    let mut previous = [0i64; 2];
    for subpath in geometry.subpaths() {
        put_varuint(&mut out, subpath.len() as u64);
        out.push(u8::from(subpath.closed));
        for a in subpath.anchors() {
            let [px, py, ix, iy, ox, oy] = a.units();
            let (point, incoming, outgoing) = ([px, py], [ix, iy], [ox, oy]);
            let implied = if a.kind == AnchorKind::SYMMETRIC { [-outgoing[0], -outgoing[1]] } else { [0; 2] };
            let (has_in, has_out) = (incoming != implied, outgoing != [0; 2]);
            out.push(a.kind.0 << 2 | u8::from(has_in) << 1 | u8::from(has_out));
            for axis in 0..2 { put_zigzag(&mut out, point[axis] - previous[axis]); }
            for handle in [incoming].into_iter().filter(|_| has_in).chain([outgoing].into_iter().filter(|_| has_out)) {
                for value in handle { put_zigzag(&mut out, value); }
            }
            previous = point;
        }
    }
    out
}
fn encode_profile(profile: &WidthProfile) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + profile.knots().len() * KNOT_BYTES * 2);
    put_varuint(&mut out, profile.knots().len() as u64);
    let mut segment = 0;
    for k in profile.knots() {
        put_varuint(&mut out, u64::from(k.segment() - segment));
        segment = k.segment();
        let [t, left, right] = k.bits().map(|v| if v == 0. { 0f32 } else { v });
        let place = if t.to_bits() == 0f32.to_bits() { KNOT_START } else if t.to_bits() == 1f32.to_bits() { KNOT_END } else { 0 };
        let even = left.to_bits() == right.to_bits();
        out.push(place | if even { KNOT_EVEN } else { 0 });
        if place == 0 { out.extend_from_slice(&t.to_le_bytes()); }
        out.extend_from_slice(&left.to_le_bytes());
        if !even { out.extend_from_slice(&right.to_le_bytes()); }
    }
    out
}
fn encode_ink_profile(profile: &InkProfile) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + profile.stops().len() * INK_STOP_BYTES);
    put_varuint(&mut out, profile.stops().len() as u64);
    let mut segment = 0;
    for s in profile.stops() {
        put_varuint(&mut out, u64::from(s.segment - segment));
        segment = s.segment;
        for v in [s.t, s.rgba[0], s.rgba[1], s.rgba[2], s.rgba[3], s.flow] {
            out.extend_from_slice(&(if v == 0. { 0f32 } else { v }).to_le_bytes());
        }
    }
    out
}
pub(crate) fn encode_color_bytes(color: &RgbColor) -> Vec<u8> {
    let space = code(&SPACES, &color.space);
    let (form, rgba) = match color.linear_rgb { Some([r, g, b]) => (1, [r, g, b, color.rgba[3]]), None => (0, color.rgba) };
    let mut out = vec![space, form];
    for v in rgba { out.extend_from_slice(&(if v == 0. { 0f32 } else { v }).to_le_bytes()); }
    out
}
fn encode_color(color: &RgbColor) -> Vec<u8> { encode_color_bytes(color) }
fn encode_opaque(out: &mut Vec<u8>, record: &OpaqueRecord) { put_record(out, record.kind, record.id, &record.properties); }
fn encode_paint(paint: &Paint) -> Vec<u8> {
    let mut out = Vec::new();
    match paint {
        Paint::Color { color, unknown } => { let mut p = Properties::new(); p.put(COLOR_VALUE, encode_color(color)); p.unknown(unknown); put_record(&mut out, COLOR, 0, &p.bytes()); }
        Paint::Gradient { gradient, unknown } => { let mut p = Properties::new(); p.put(GRADIENT_VALUE, text_wire::encode_gradient(gradient)); p.unknown(unknown); put_record(&mut out, GRADIENT, 0, &p.bytes()); }
        Paint::Opaque(record) => encode_opaque(&mut out, record),
    }
    out
}
fn encode_paint_entry(out: &mut Vec<u8>, entry: &PaintEntry) {
    match entry {
        PaintEntry::Fill(fill) => {
            let mut p = Properties::new();
            p.put(PAINT, encode_paint(&fill.paint));
            p.unknown(&fill.unknown);
            put_record(out, FILL, 0, &p.bytes());
        }
        PaintEntry::Stroke(s) => {
            let mut p = Properties::new();
            p.put(PAINT, encode_paint(&s.paint));
            if s.width != Stroke::DEFAULT_WIDTH { let mut width = Vec::new(); put_varuint(&mut width, (s.width * UNITS).round() as u64); p.put(WIDTH, width); }
            if s.cap != Cap::Butt { p.put(CAP, vec![code(&CAPS, &s.cap)]); }
            if s.join != Join::Miter { p.put(JOIN, vec![code(&JOINS, &s.join)]); }
            if s.miter_limit != Stroke::DEFAULT_MITER_LIMIT { p.put(MITER_LIMIT, (if s.miter_limit == 0. { 0f64 } else { s.miter_limit }).to_le_bytes().to_vec()); }
            if let Some(profile) = &s.profile { p.put(PROFILE, encode_profile(profile)); }
            if let Some(ink_profile) = &s.ink_profile { p.put(INK_PROFILE, encode_ink_profile(ink_profile)); }
            p.unknown(&s.unknown);
            put_record(out, STROKE, 0, &p.bytes());
        }
        PaintEntry::Opaque(record) => encode_opaque(out, record),
    }
}
pub(super) fn encode_style(style: &Style) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in style.entries.iter() { encode_paint_entry(&mut out, entry); }
    out
}
pub(crate) fn validate_style_in_memory(style: &Style, ctx: PaintStreamContext, state: &mut CheckState) -> CheckResult<(Option<Style>, Option<u64>)> {
    if style.entries.len().saturating_mul(2) <= MAX_RECORDS
        && style.entries.iter().all(|e| matches!(e, PaintEntry::Fill(Fill { paint: Paint::Color { color, unknown: None }, unknown: None })
            if color.linear_rgb.is_none() && (0.0..=1.0).contains(&color.rgba[3]) && color.rgba.iter().all(|v| v.is_finite() && v.to_bits() != (-0.0f32).to_bits())))
    {
        return Ok((None, None));
    }
    let (decoded, max_slot) = decode_paint_stream(&encode_style(style), 0, ctx, usize::MAX, state)?;
    Ok((Some(decoded), max_slot))
}
pub(crate) fn validate_steps(steps: &StepList, is_text: bool, media_len: usize) -> Result<(), &'static str> {
    let bytes = encode_steps(steps);
    let mut state = crate::authored::text::CheckState::default();
    let ctx = if is_text { PaintStreamContext::TextSteps } else { PaintStreamContext::GroupSteps };
    let (_, max_media) = decode_step_stream(&bytes, 0, ctx, usize::MAX, &mut state)
        .map_err(|e| e.message)?;
    if state.outcome >= crate::authored::text::CheckOutcome::Settled {
        return Err(state.primary.map_or("Invalid steps", |e| e.message));
    }
    if max_media.is_some_and(|m| m >= media_len as u64) {
        return Err("Step paint references a missing media slot");
    }
    Ok(())
}
pub(super) fn encode_steps(steps: &StepList) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in steps.entries.iter() {
        match entry {
            StepEntry::Paint(entry) => encode_paint_entry(&mut out, entry),
            StepEntry::Contents { unknown } => {
                let mut p = Properties::new();
                p.unknown(unknown);
                put_record(&mut out, CONTENTS, 0, &p.bytes());
            }
            StepEntry::Map { op, unknown } => {
                let mut p = Properties::new();
                p.put(STEP_OP, text_wire::encode_step_op(op));
                p.unknown(unknown);
                put_record(&mut out, STEP, 0, &p.bytes());
            }
        }
    }
    out
}
fn required(path: &PathItem) -> Properties {
    let mut p = Properties::new();
    p.put(GEOMETRY, encode_geometry(&path.geometry));
    if path.fill_rule != FillRule::NonZero { p.put(FILL_RULE, vec![1]); }
    if !path.style.entries.is_empty() { p.put(STYLE, encode_style(&path.style)); }
    if path.hidden { p.put(HIDDEN, vec![1]); }
    p
}
pub(super) fn fingerprint(path: &PathItem) -> [u8; 16] {
    use sha2::Digest;
    let mut bytes = Vec::new();
    put_varuint(&mut bytes, PATH);
    bytes.extend(required(path).bytes());
    sha2::Sha256::digest(&bytes)[..16].try_into().unwrap()
}
pub(super) fn encode_shape(shape: &LiveShape, print: [u8; 16]) -> Vec<u8> {
    let (kind, extra) = match shape.kind {
        ShapeKind::Rectangle { radii } => (1, radii.to_vec()),
        ShapeKind::Ellipse => (2, Vec::new()),
        ShapeKind::Polygon { corners } => (3, vec![f64::from(corners)]),
        ShapeKind::Star { points, inner } => (4, vec![f64::from(points), inner]),
    };
    let mut out = vec![kind];
    for v in [shape.center[0], shape.center[1], shape.size[0], shape.size[1], shape.rotation].into_iter().chain(extra) { out.extend_from_slice(&(if v == 0. { 0f64 } else { v }).to_le_bytes()); }
    out.extend_from_slice(&print);
    out
}
fn decode_shape(value: &[u8]) -> Option<(LiveShape, [u8; 16])> {
    let (&kind, rest) = value.split_first()?;
    let numbers = match kind { 1 => 9, 2 => 5, 3 => 6, 4 => 7, _ => return None };
    if rest.len() != numbers * 8 + 16 { return None; }
    let v: Vec<f64> = rest[..numbers * 8].as_chunks::<8>().0.iter().map(|b| f64::from_le_bytes(*b)).collect();
    if !v.iter().all(|n| n.is_finite()) || v[2] < 0. || v[3] < 0. { return None; }
    let count = |n: f64| (n.fract() == 0. && n >= 0. && n <= f64::from(u32::MAX)).then_some(n as u32);
    let kind = match kind {
        1 => ShapeKind::Rectangle { radii: [v[5], v[6], v[7], v[8]] },
        2 => ShapeKind::Ellipse,
        3 => ShapeKind::Polygon { corners: count(v[5])? },
        _ => ShapeKind::Star { points: count(v[5])?, inner: v[6] },
    };
    if !kind.valid() { return None; }
    Some((LiveShape { kind, center: [v[0], v[1]], size: [v[2], v[3]], rotation: v[4] }, rest[numbers * 8..].try_into().unwrap()))
}
fn encode_clip((geo, rule): &(PathGeometry, FillRule)) -> Vec<u8> {
    let mut out = encode_geometry(geo);
    out.push(*rule as u8);
    out
}
fn encode_affine(affine: Affine64) -> Vec<u8> {
    let mut data = Vec::with_capacity(48);
    for value in affine.canonical().0 { data.extend_from_slice(&value.to_le_bytes()); }
    data
}
fn encode_path(out: &mut Vec<u8>, path: &PathItem) {
    let mut p = required(path);
    if let Some(shape) = &path.shape { p.put(LIVE_SHAPE, encode_shape(shape, fingerprint(path))); }
    else if let Some(balloon) = &path.balloon { p.put(LIVE_SHAPE, super::text_frame::encode_balloon(balloon, fingerprint(path))); }
    if let Some(name) = path.name.as_deref().filter(|n| !n.is_empty()) { p.put(NAME, name.as_bytes().to_vec()); }
    if path.locked { p.put(LOCKED, vec![1]); }
    if let Some(clip) = &path.clip { p.put(CLIP, encode_clip(clip)); }
    p.unknown(&path.unknown);
    put_record(out, PATH, path.id.0, &p.bytes());
}
fn encode_text(out: &mut Vec<u8>, text: &TextItem) {
    let mut p = Properties::new();
    if let Some(steps) = &text.steps { p.put(STYLE, encode_steps(steps)); }
    if text.hidden { p.put(HIDDEN, vec![1]); }
    if let Some(name) = text.name.as_deref().filter(|n| !n.is_empty()) { p.put(NAME, name.as_bytes().to_vec()); }
    if text.locked { p.put(LOCKED, vec![1]); }
    let mut v15 = Vec::new(); put_varuint(&mut v15, text.story_slot as u64); p.put(TEXT_STORY, v15);
    let mut v16 = Vec::new(); put_varuint(&mut v16, text.result_slot as u64); p.put(TEXT_RESULT, v16);
    if !text.placement.is_identity() { p.put(PLACEMENT, encode_affine(text.placement)); }
    p.put(TEXT_FRAME, text.frame_bytes.to_vec());
    if !text.media.is_empty() {
        let mut v19 = Vec::new();
        for &slot in text.media.iter() { put_varuint(&mut v19, slot as u64); }
        p.put(MEDIA_TABLE, v19);
    }
    if !text.links.is_empty() {
        let mut v22 = Vec::new();
        for &id in text.links.iter() { put_varuint(&mut v22, id.0); }
        p.put(LINK_TABLE, v22);
    }
    p.unknown(&text.unknown);
    put_record(out, TEXT, text.id.0, &p.bytes());
}
fn encode_group(out: &mut Vec<u8>, group: &GroupItem) {
    let mut p = Properties::new();
    if let Some(steps) = &group.steps { p.put(STYLE, encode_steps(steps)); }
    if group.hidden { p.put(HIDDEN, vec![1]); }
    if let Some(name) = group.name.as_deref().filter(|n| !n.is_empty()) { p.put(NAME, name.as_bytes().to_vec()); }
    if group.locked { p.put(LOCKED, vec![1]); }
    if !group.placement.is_identity() { p.put(PLACEMENT, encode_affine(group.placement)); }
    if let Some(clip) = &group.clip { p.put(CLIP, encode_clip(clip)); }
    if group.opacity != 1.0 { p.put(GROUP_OPACITY, (if group.opacity == 0. { 0f64 } else { group.opacity }).to_le_bytes().to_vec()); }
    p.unknown(&group.unknown);
    put_record(out, GROUP, group.id.0, &p.bytes());
}
pub fn encode_anchor(affine: Affine64, unknown: &Unknown) -> Vec<u8> {
    let mut p = Properties::new();
    p.put(ANCHOR_AFFINE, encode_affine(affine));
    p.unknown(unknown);
    let mut out = Vec::new();
    put_record(&mut out, ANCHOR, 0, &p.bytes());
    out
}
pub fn encode_chunk(chunk: &VectorChunk) -> Vec<u8> {
    encode_records(chunk)
}
pub(crate) fn encode_record(out: &mut Vec<u8>, record: &Record) {
    match record {
        Record::Path(path) => encode_path(out, path),
        Record::Text(text) => encode_text(out, text),
        Record::Group(group) => encode_group(out, group),
        Record::Opaque(record) => encode_opaque(out, record),
        Record::End => out.push(0),
    }
}
pub(crate) fn record_properties_fit(record: &Record) -> bool {
    fn check(data: &[u8], depth: u32) -> bool {
        if depth > MAX_DEPTH { return false; }
        let mut bytes = Bytes::new(data);
        while !bytes.done() {
            let Ok(frame) = framed_raw(&mut bytes) else { return false; };
            let Some(f) = frame else { continue };
            let Ok(fields) = properties(f.properties) else { return false; };
            if fields.into_iter().any(|(tag, value)| ValueClass::of(tag) == ValueClass::Nested && !check(value, depth + 1)) { return false; }
        }
        true
    }
    let mut out = Vec::new();
    encode_record(&mut out, record);
    check(&out, 0)
}
fn encode_records(chunk: &VectorChunk) -> Vec<u8> {
    let mut out = Vec::new();
    for record in chunk.records() { encode_record(&mut out, record); }
    out
}
