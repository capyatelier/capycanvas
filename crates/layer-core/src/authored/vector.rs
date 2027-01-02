use super::{Affine64, Resource};
use crate::color::RgbColor;
use std::{collections::{BTreeMap, BTreeSet, HashMap, HashSet}, hash::{BuildHasherDefault, Hasher}, sync::{Arc, Mutex, OnceLock}};

mod balloon;
mod erase;
mod faces;
mod index;
pub mod image_mask;
mod letter_paths;
pub mod map;
mod ops;
mod outline;
#[cfg(test)]
mod ink_profile_tests;
#[cfg(test)]
mod ops_tests;
mod plan;
mod points;
mod shape;
pub mod region;
mod trace;
mod tree;
pub use balloon::{BalloonLinkSpec, BalloonMerge, OUTSIDE_CLIP, ResolvedAttachment, TextUpdate, baked_body_frame, clip_geometry_for_path, rect_clip};
pub use tree::EncodedText;
pub(crate) use tree::drawn_bounds;
pub use erase::{EraseMode, Eraser, Origin, Painted, build_subpath, carry_ink, portion, remap_ink_to_geometry, remap_origin_knots};
pub use faces::{FaceLine, SealId, VectorFace, vector_face, vector_faces};
pub use outline::normalize_outline_points;
pub use plan::{
    BindingId, CutMask, DrawPlan, ImageBinding, ItemEntry, Mask, MaskCache, MaskId, OutlineBudget,
    PlanOp, PlanStep, PlaybackRef, SuffixId, SuffixNode, chain_is_simple, chain_stretch,
    map_rings_through_chain, resolve_mapped_mask, resolve_mask, resolve_mask_rings, rings_bounds_opt,
};
pub use points::{AnchorRef, SegmentHit, closest_segment};
pub use shape::{BEND_STYLES, TextPlane, affine_at_middle, origin_shift};
pub use index::VectorIndex;
pub use trace::{ContourTrace, contour_owners};
pub use tree::{AreaCut, LinkedAreaShape, ResolvedAreaContext, TreeTarget};
#[cfg(any(test, feature = "test-support"))]
pub use tree::{count_tree_builds, count_tree_work};

pub const ANCHOR_RUN: usize = 256;
pub const CHUNK_RECORDS: usize = 64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ItemId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange { Front, Forward, Backward, Back }

#[derive(Default)]
pub struct IdHasher(u64);
impl Hasher for IdHasher {
    #[inline] fn finish(&self) -> u64 { self.0 ^ (self.0 >> 32) ^ (self.0 >> 48) }
    #[inline] fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for &word in words { self.write_u64(u64::from_le_bytes(word)); }
        if !rest.is_empty() { let mut word = [0; 8]; word[..rest.len()].copy_from_slice(rest); self.write_u64(u64::from_le_bytes(word)); }
    }
    #[inline] fn write_u8(&mut self, value: u8) { self.write_u64(u64::from(value)); }
    #[inline] fn write_u64(&mut self, value: u64) { self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x9e37_79b9_7f4a_7c15); }
    #[inline] fn write_u128(&mut self, value: u128) { self.write_u64(value as u64); self.write_u64((value >> 64) as u64); }
    #[inline] fn write_u32(&mut self, value: u32) { self.write_u64(u64::from(value)); }
    #[inline] fn write_usize(&mut self, value: usize) { self.write_u64(value as u64); }
    #[inline] fn write_i32(&mut self, value: i32) { self.write_u64(u64::from(value as u32)); }
}
pub type IdBuild = BuildHasherDefault<IdHasher>;
pub(crate) type IdSet = HashSet<ItemId, IdBuild>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AnchorKind(pub u8);
impl AnchorKind {
    pub const CORNER: Self = Self(0);
    pub const SMOOTH: Self = Self(1);
    pub const SYMMETRIC: Self = Self(2);
    pub fn editable(self) -> Self { if self.0 <= 2 { self } else { Self::CORNER } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor { point: [f32; 2], in_handle: [f32; 2], out_handle: [f32; 2], pub kind: AnchorKind }
pub const GRID: f64 = 256.;
pub const MAX_COORDINATE: f64 = 8_388_608.;
pub fn snap(value: f64) -> f64 { (value * GRID).round() / GRID }
fn narrow(v: [f64; 2]) -> [f32; 2] { v.map(|value| snap(value) as f32) }
fn widen(v: [f32; 2]) -> [f64; 2] { [f64::from(v[0]), f64::from(v[1])] }
impl Anchor {
    pub fn new(point: [f64; 2], in_handle: [f64; 2], out_handle: [f64; 2], kind: AnchorKind) -> Self {
        Self { point: narrow(point), in_handle: narrow(in_handle), out_handle: narrow(out_handle), kind }
    }
    pub fn corner(point: [f64; 2]) -> Self { Self::new(point, [0.; 2], [0.; 2], AnchorKind::CORNER) }
    pub fn from_units(units: [i64; 6], kind: AnchorKind) -> Option<Self> {
        if !units.iter().all(|&unit| unit.unsigned_abs() < 1 << f32::MANTISSA_DIGITS || unit as f32 as i64 == unit) { return None; }
        let v = units.map(|unit| unit as f32 * (1. / GRID as f32));
        Some(Self { point: [v[0], v[1]], in_handle: [v[2], v[3]], out_handle: [v[4], v[5]], kind })
    }
    pub fn units(&self) -> [i64; 6] { self.bits().map(|value| (f64::from(value) * GRID) as i64) }
    pub fn bits(&self) -> [f32; 6] {
        [self.point[0], self.point[1], self.in_handle[0], self.in_handle[1], self.out_handle[0], self.out_handle[1]]
    }
    pub fn point(&self) -> [f64; 2] { widen(self.point) }
    pub fn in_handle(&self) -> [f64; 2] { widen(self.in_handle) }
    pub fn out_handle(&self) -> [f64; 2] { widen(self.out_handle) }
    pub fn with_out_handle(self, handle: [f64; 2]) -> Self { Self { out_handle: narrow(handle), ..self } }
    pub fn incoming(&self) -> [f64; 2] { let [p, h] = [self.point(), self.in_handle()]; [p[0] + h[0], p[1] + h[1]] }
    pub fn outgoing(&self) -> [f64; 2] { let [p, h] = [self.point(), self.out_handle()]; [p[0] + h[0], p[1] + h[1]] }
    fn finite(&self) -> bool { self.bits().iter().all(|v| v.is_finite() && f64::from(v.abs()) < MAX_COORDINATE) }
    pub fn transformed(&self, map: impl Fn([f64; 2]) -> [f64; 2]) -> Self {
        let point = map(self.point());
        let relative = |handle: [f64; 2]| { let [x, y] = map(handle); [x - point[0], y - point[1]] };
        Self::new(point, relative(self.incoming()), relative(self.outgoing()), self.kind)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment { pub from: [f64; 2], pub control: [[f64; 2]; 2], pub to: [f64; 2] }
impl Segment {
    pub fn is_line(&self) -> bool { self.control[0] == self.from && self.control[1] == self.to }
    pub fn point(&self, t: f64) -> [f64; 2] {
        let u = 1. - t;
        let [a, b, c, d] = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
        std::array::from_fn(|i| a * self.from[i] + b * self.control[0][i] + c * self.control[1][i] + d * self.to[i])
    }
    pub fn map(&self, map: impl Fn([f64; 2]) -> [f64; 2]) -> Self {
        Self { from: map(self.from), control: [map(self.control[0]), map(self.control[1])], to: map(self.to) }
    }
    pub fn flatten(&self, tolerance: f64, mut emit: impl FnMut([f64; 2], f64)) {
        let [p0, p1, p2, p3] = [self.from, self.control[0], self.control[1], self.to];
        let second = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| ((a[0] - 2. * b[0] + c[0]).powi(2) + (a[1] - 2. * b[1] + c[1]).powi(2)).sqrt();
        let bend = second(p0, p1, p2).max(second(p1, p2, p3));
        let count = if self.is_line() { 1 } else { ((0.75 * bend / tolerance).sqrt().ceil() as usize).clamp(1, 4096) };
        for i in 1..count { let t = i as f64 / count as f64; emit(self.point(t), t); }
        emit(p3, 1.);
    }
    pub fn bounds(&self) -> [f64; 4] {
        [self.from, self.control[0], self.control[1], self.to].into_iter().fold(
            [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
            |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])],
        )
    }
    pub fn split(&self, t: f64) -> (Self, Self) {
        let lerp = |a: [f64; 2], b: [f64; 2]| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
        let [p0, p1, p2, p3] = [self.from, self.control[0], self.control[1], self.to];
        let (a, b, c) = (lerp(p0, p1), lerp(p1, p2), lerp(p2, p3));
        let (d, e) = (lerp(a, b), lerp(b, c));
        let mid = lerp(d, e);
        (Self { from: p0, control: [a, d], to: mid }, Self { from: mid, control: [e, c], to: p3 })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Subpath { runs: Box<[Arc<[Anchor]>]>, len: usize, pub closed: bool }
impl Subpath {
    pub fn new(anchors: &[Anchor], closed: bool) -> Self {
        Self { runs: anchors.chunks(ANCHOR_RUN).map(Arc::from).collect(), len: anchors.len(), closed }
    }
    pub fn len(&self) -> usize { self.len }
    pub fn is_empty(&self) -> bool { self.len == 0 }
    pub fn runs(&self) -> &[Arc<[Anchor]>] { &self.runs }
    pub fn anchor(&self, index: usize) -> &Anchor { &self.runs[index / ANCHOR_RUN][index % ANCHOR_RUN] }
    pub fn anchors(&self) -> impl ExactSizeIterator<Item = &Anchor> + DoubleEndedIterator + Clone {
        AnchorIter { subpath: self, front: 0, back: self.len }
    }
    pub fn to_vec(&self) -> Vec<Anchor> { self.anchors().copied().collect() }
    pub fn open_ends(&self) -> Option<[[f64; 2]; 2]> { (!self.closed).then(|| [self.anchor(0).point(), self.anchor(self.len - 1).point()]) }
    pub fn segment_count(&self) -> usize { if self.closed { self.len } else { self.len.saturating_sub(1) } }
    pub fn segment(&self, index: usize) -> Segment {
        let (a, b) = (self.anchor(index), self.anchor((index + 1) % self.len));
        Segment { from: a.point(), control: [a.outgoing(), b.incoming()], to: b.point() }
    }
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ { (0..self.segment_count()).map(|i| self.segment(i)) }
    pub fn with_anchor(&self, index: usize, anchor: Anchor) -> Self {
        let mut runs = self.runs.to_vec();
        let run = &mut runs[index / ANCHOR_RUN];
        let mut anchors = run.to_vec();
        anchors[index % ANCHOR_RUN] = anchor;
        *run = anchors.into();
        Self { runs: runs.into(), len: self.len, closed: self.closed }
    }
    pub fn map_runs(&self, map: impl Fn(&Anchor) -> Anchor) -> Self {
        Self { runs: self.runs.iter().map(|run| run.iter().map(&map).collect()).collect(), len: self.len, closed: self.closed }
    }
}
#[derive(Clone)]
struct AnchorIter<'a> { subpath: &'a Subpath, front: usize, back: usize }
impl<'a> Iterator for AnchorIter<'a> {
    type Item = &'a Anchor;
    fn next(&mut self) -> Option<&'a Anchor> {
        (self.front < self.back).then(|| { self.front += 1; self.subpath.anchor(self.front - 1) })
    }
    fn size_hint(&self) -> (usize, Option<usize>) { (self.back - self.front, Some(self.back - self.front)) }
}
impl DoubleEndedIterator for AnchorIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        (self.front < self.back).then(|| { self.back -= 1; self.subpath.anchor(self.back) })
    }
}
impl ExactSizeIterator for AnchorIter<'_> {}

#[derive(Clone, Debug)]
pub struct PathGeometry { subpaths: Box<[Subpath]>, hull: [f64; 4], anchors: usize, segments: usize, content: crate::raster::ContentName }
impl PartialEq for PathGeometry {
    fn eq(&self, other: &Self) -> bool { self.subpaths == other.subpaths }
}
impl PathGeometry {
    pub fn new(subpaths: Vec<Subpath>) -> Result<Self, &'static str> {
        if subpaths.is_empty() { return Err("A path requires a subpath"); }
        let mut hull = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        let (mut anchors, mut segments) = (0usize, 0usize);
        for subpath in &subpaths {
            if subpath.is_empty() { return Err("A subpath requires an anchor"); }
            anchors += subpath.len();
            segments += subpath.segment_count();
            for anchor in subpath.anchors() {
                if !anchor.finite() { return Err("Path coordinates must be finite and within the admitted range"); }
                for point in [anchor.point(), anchor.incoming(), anchor.outgoing()] {
                    if !point.iter().all(|v| v.is_finite()) { return Err("Path coordinates must be finite"); }
                    hull = [hull[0].min(point[0]), hull[1].min(point[1]), hull[2].max(point[0]), hull[3].max(point[1])];
                }
            }
        }
        Ok(Self { subpaths: subpaths.into(), hull, anchors, segments, content: crate::raster::ContentName::fresh() })
    }
    pub fn content_version(&self) -> crate::raster::ContentVersion { self.content.into() }
    pub fn subpaths(&self) -> &[Subpath] { &self.subpaths }
    pub fn hull(&self) -> [f64; 4] { self.hull }
    pub fn anchor_count(&self) -> usize { self.anchors }
    pub fn segment_count(&self) -> usize { self.segments }
    pub fn segments(&self) -> impl Iterator<Item = Segment> + '_ { self.subpaths.iter().flat_map(Subpath::segments) }
    #[inline]
    pub fn transformed(&self, map: impl Fn([f64; 2]) -> [f64; 2]) -> Result<Self, &'static str> {
        Self::new(self.subpaths.iter().map(|s| s.map_runs(|a| a.transformed(&map))).collect())
    }
    pub fn with_subpath(&self, index: usize, subpath: Subpath) -> Result<Self, &'static str> {
        let mut subpaths = self.subpaths.to_vec();
        subpaths[index] = subpath;
        Self::new(subpaths)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FillRule { #[default] NonZero, EvenOdd }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Cap { #[default] Butt, Round, Square }
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Join { #[default] Miter, Round, Bevel }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WidthKnot { segment: u32, t: f32, left: f32, right: f32 }
impl WidthKnot {
    pub fn new(segment: u32, t: f64, left: f64, right: f64) -> Self { Self { segment, t: t as f32, left: left as f32, right: right as f32 } }
    pub fn bits(&self) -> [f32; 3] { [self.t, self.left, self.right] }
    pub fn segment(&self) -> u32 { self.segment }
    pub fn t(&self) -> f64 { f64::from(self.t) }
    pub fn left(&self) -> f64 { f64::from(self.left) }
    pub fn right(&self) -> f64 { f64::from(self.right) }
    fn place(&self) -> f64 { f64::from(self.segment) + self.t() }
}
#[derive(Clone, Debug, PartialEq)]
pub struct WidthProfile { knots: Box<[WidthKnot]> }
impl WidthProfile {
    pub fn segment_knots(&self, segment: u32) -> &[WidthKnot] {
        &self.knots[self.knots.partition_point(|k| k.segment() < segment)..self.knots.partition_point(|k| k.segment() <= segment)]
    }
    pub fn new(knots: Vec<WidthKnot>) -> Result<Self, &'static str> {
        if knots.is_empty() { return Err("A width profile requires a knot"); }
        for knot in &knots {
            if !(0.0..=1.0).contains(&knot.t) { return Err("Width knot parameter is outside the segment"); }
            if !(knot.left.is_finite() && knot.right.is_finite() && knot.left >= 0. && knot.right >= 0.) { return Err("Width factors must be finite and nonnegative"); }
        }
        if knots.windows(2).any(|w| (w[0].segment, w[0].t) >= (w[1].segment, w[1].t)) { return Err("Width knots must be ordered along the path"); }
        Ok(Self { knots: knots.into() })
    }
    pub fn knots(&self) -> &[WidthKnot] { &self.knots }
    pub fn mirrored(&self) -> Option<Self> {
        self.knots.iter().any(|k| k.left != k.right).then(|| Self { knots: self.knots.iter().map(|k| WidthKnot { left: k.right, right: k.left, ..*k }).collect() })
    }
    pub fn max_factor(&self) -> f64 { self.knots.iter().map(|k| k.left().max(k.right())).fold(0., f64::max) }
    pub fn at(&self, segment: u32, t: f64) -> [f64; 2] {
        let position = f64::from(segment) + t;
        let after = self.knots.partition_point(|k| (k.segment(), k.t()) <= (segment, t));
        if after == 0 { let k = &self.knots[0]; return [k.left(), k.right()]; }
        if after == self.knots.len() { let k = &self.knots[after - 1]; return [k.left(), k.right()]; }
        let (a, b) = (&self.knots[after - 1], &self.knots[after]);
        let span = b.place() - a.place();
        let f = if span > 0. { (position - a.place()) / span } else { 0. };
        [a.left() + (b.left() - a.left()) * f, a.right() + (b.right() - a.right()) * f]
    }
    pub fn validate_for(&self, segments: usize) -> Result<(), &'static str> {
        if self.knots.iter().any(|k| k.segment as usize >= segments.max(1)) { return Err("Width knot names a missing segment"); }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkStop { pub segment: u32, pub t: f32, pub rgba: [f32; 4], pub flow: f32 }
#[derive(Clone, Debug, PartialEq)]
pub struct InkProfile { stops: Box<[InkStop]> }
impl InkProfile {
    pub fn new(stops: Vec<InkStop>) -> Result<Self, &'static str> {
        if stops.is_empty() { return Err("An ink profile requires a stop"); }
        if stops.len() > crate::package::vector_records::MAX_PROPERTY_BYTES / 25 { return Err("Ink profile exceeds property admission"); }
        for stop in &stops {
            if !(0.0..=1.0).contains(&stop.t) { return Err("Ink stop parameter is outside the segment"); }
            if !stop.rgba[..3].iter().all(|v| v.is_finite()) || !(0.0..=1.0).contains(&stop.rgba[3]) || !(0.0..=1.0).contains(&stop.flow) {
                return Err("Ink stop values must be finite with alpha and flow between 0 and 1");
            }
        }
        if stops.windows(2).any(|w| (w[0].segment, w[0].t) >= (w[1].segment, w[1].t)) { return Err("Ink stops must be ordered along the path"); }
        Ok(Self { stops: stops.into() })
    }
    pub fn stops(&self) -> &[InkStop] { &self.stops }
    pub fn segment_stops(&self, segment: u32) -> &[InkStop] {
        &self.stops[self.stops.partition_point(|s| s.segment < segment)..self.stops.partition_point(|s| s.segment <= segment)]
    }
    pub fn at(&self, segment: u32, t: f64) -> InkStop {
        let after = self.stops.partition_point(|s| (s.segment, f64::from(s.t)) <= (segment, t));
        self.at_from(segment, t, after)
    }
    pub(crate) fn at_from(&self, segment: u32, t: f64, after: usize) -> InkStop {
        if after == 0 { return InkStop { segment, t: t as f32, ..self.stops[0] }; }
        let a = self.stops[after - 1];
        if after == self.stops.len() || (a.segment, f64::from(a.t)) == (segment, t) { return InkStop { segment, t: t as f32, ..a }; }
        let b = self.stops[after];
        let dist = |s0: u32, t0: f64, s1: u32, t1: f64| {
            if s0 == s1 { t1 - t0 } else { f64::from(s1 - s0 - 1) + (1. - t0) + t1 }
        };
        let da = dist(a.segment, f64::from(a.t), segment, t).max(0.);
        let db = dist(segment, t, b.segment, f64::from(b.t)).max(0.);
        let sum = da + db;
        let (wa, wb) = if sum > 0. { (db / sum, da / sum) } else { (1., 0.) };
        let mix = |u: f32, v: f32| (f64::from(u) * wa + f64::from(v) * wb) as f32;
        InkStop { segment, t: t as f32, rgba: std::array::from_fn(|i| mix(a.rgba[i], b.rgba[i])), flow: mix(a.flow, b.flow) }
    }
    pub fn validate_for(&self, segments: usize) -> Result<(), &'static str> {
        if self.stops.last().is_some_and(|s| s.segment as usize >= segments) { return Err("Ink stop names a missing segment"); }
        Ok(())
    }
    pub(crate) fn wire_bound(&self) -> usize { 16usize.saturating_add(self.stops.len().saturating_mul(29)) }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct OpaqueRecord { pub kind: u64, pub id: u64, pub properties: Arc<[u8]> }
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnknownProperty { pub tag: u64, pub value: Arc<[u8]> }
pub type Unknown = Option<Arc<[UnknownProperty]>>;

pub const IGNORABLE: u64 = 1;
pub const COPY_SAFE: u64 = 2;
pub const PARENT: u64 = 4;
pub fn retained(unknown: &Unknown, content_changed: bool) -> Unknown {
    if !content_changed { return unknown.clone(); }
    let kept: Vec<_> = unknown.iter().flat_map(|u| u.iter()).filter(|p| p.tag & COPY_SAFE != 0).cloned().collect();
    (!kept.is_empty()).then(|| kept.into())
}

#[derive(Clone, Debug, PartialEq)]
pub enum Paint {
    Color { color: RgbColor, unknown: Unknown },
    Gradient { gradient: Arc<super::text::Gradient>, unknown: Unknown },
    Opaque(OpaqueRecord),
}
impl Paint {
    pub fn color(color: RgbColor) -> Self { Self::Color { color, unknown: None } }
    pub fn rgb(&self) -> Option<RgbColor> { if let Self::Color { color, .. } = self { Some(*color) } else { None } }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Fill { pub paint: Paint, pub unknown: Unknown }
#[derive(Clone, Debug, PartialEq)]
pub struct Stroke {
    pub paint: Paint,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub miter_limit: f64,
    pub profile: Option<Arc<WidthProfile>>,
    pub ink_profile: Option<Arc<InkProfile>>,
    pub unknown: Unknown,
}
impl Stroke {
    pub fn flatten_segment(&self, segment: &Segment, index: u32, tolerance: f64, scale: f64, mut emit: impl FnMut([f64; 2], f64)) {
        let Some(profile) = &self.profile else { segment.flatten(tolerance, emit); return };
        let knots = profile.segment_knots(index);
        let first = profile.at(index, 0.);
        if profile.at(index, 1.) == first && knots.iter().all(|k| [k.left(), k.right()] == first) { segment.flatten(tolerance, emit); return; }
        let width = |t| profile.at(index, t).map(|f| f * self.width * 0.5 * scale);
        fn flatten(segment: &Segment, width: &impl Fn(f64) -> [f64; 2], knots: &[WidthKnot], [a, b]: [f64; 2], tolerance: f64, depth: u32, emit: &mut impl FnMut([f64; 2], f64)) {
            let knots = &knots[knots.partition_point(|k| k.t() <= a)..knots.partition_point(|k| k.t() < b)];
            let (from, to, wa, wb) = (segment.point(a), segment.point(b), width(a), width(b));
            let d = [to[0] - from[0], to[1] - from[1]];
            let length = d[0] * d[0] + d[1] * d[1];
            let accurate = [0.25, 0.5, 0.75].into_iter().map(|s| a + (b - a) * s)
                .chain(knots.iter().map(WidthKnot::t)).all(|t| {
                let s = (t - a) / (b - a);
                let (p, w) = (segment.point(t), width(t));
                let u = if length > 0. { (((p[0] - from[0]) * d[0] + (p[1] - from[1]) * d[1]) / length).clamp(0., 1.) } else { s };
                (0..2).map(|i| (w[i] - wa[i] - (wb[i] - wa[i]) * u).abs()).fold(0., f64::max) <= tolerance
            });
            if accurate || depth == 24 { emit(to, b); } else {
                let middle = (a + b) * 0.5;
                flatten(segment, width, knots, [a, middle], tolerance, depth + 1, emit);
                flatten(segment, width, knots, [middle, b], tolerance, depth + 1, emit);
            }
        }
        let mut from = 0.;
        segment.flatten(tolerance, |_, to| {
            flatten(segment, &width, knots, [from, to], tolerance, 0, &mut emit);
            from = to;
        });
    }
    pub const DEFAULT_WIDTH: f64 = 1.;
    pub const DEFAULT_MITER_LIMIT: f64 = 4.;
    pub fn new(paint: Paint, width: f64) -> Self {
        Self { paint, width, cap: Cap::Butt, join: Join::Miter, miter_limit: Self::DEFAULT_MITER_LIMIT, profile: None, ink_profile: None, unknown: None }
    }
    pub fn reach(&self) -> f64 {
        let half = self.width * 0.5 * self.profile.as_ref().map_or(1., |p| p.max_factor());
        let join = if self.join == Join::Miter { self.miter_limit.max(1.) } else { 1. };
        let cap = if self.cap == Cap::Square { std::f64::consts::SQRT_2 } else { 1. };
        half * join.max(cap)
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(self.width.is_finite() && self.width >= 0. && self.width < MAX_COORDINATE) { return Err("Stroke width must be finite, nonnegative and within the admitted range"); }
        if !(self.miter_limit.is_finite() && self.miter_limit >= 1.) { return Err("Miter limit must be at least one"); }
        if self.ink_profile.is_some() && !matches!(self.paint, Paint::Color { .. }) { return Err("Ink profile requires a color stroke"); }
        Ok(())
    }
    pub fn set_ink(&mut self, stops: Vec<InkStop>, segments: usize) -> Result<(), &'static str> {
        let Paint::Color { color, unknown } = &mut self.paint else { return Err("Ink profile requires a color stroke"); };
        if stops.is_empty() {
            if self.ink_profile.is_none() { return Ok(()); }
            if segments > 0 { return Err("Ink profile cannot be cleared on geometry with segments"); }
            self.ink_profile = None;
            self.unknown = retained(&self.unknown, true);
            return Ok(());
        }
        let profile = InkProfile::new(stops)?;
        profile.validate_for(segments)?;
        if self.ink_profile.as_deref() == Some(&profile) { return Ok(()); }
        let first = profile.stops[0];
        let constant = profile.stops[1..].iter().all(|s| s.rgba == first.rgba && s.flow == first.flow);
        let rgba = if constant { [first.rgba[0], first.rgba[1], first.rgba[2], (f64::from(first.rgba[3]) * f64::from(first.flow)) as f32] } else { first.rgba };
        let color_changed = color.linear_in(color.space).ok() != Some(rgba);
        let next_color = color_changed.then(|| RgbColor::from_linear(color.space, rgba).map_err(|_| "Ink color exceeds supported color range")).transpose()?;
        let stroke_changed = !constant || self.ink_profile.is_some() || color_changed;
        if let Some(next_color) = next_color {
            *color = next_color;
            *unknown = retained(unknown, true);
        }
        self.ink_profile = (!constant).then(|| Arc::new(profile));
        if stroke_changed { self.unknown = retained(&self.unknown, true); }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum PaintEntry {
    Fill(Fill),
    Stroke(Stroke),
    Opaque(OpaqueRecord),
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style { pub entries: Box<[PaintEntry]> }
impl Style {
    pub fn new(entries: Vec<PaintEntry>) -> Self {
        Self { entries: entries.into_iter().map(|entry| match entry { PaintEntry::Stroke(stroke) => PaintEntry::Stroke(Stroke { width: snap(stroke.width), ..stroke }), entry => entry }).collect() }
    }
    pub fn reach(&self) -> f64 {
        self.entries.iter().map(|e| if let PaintEntry::Stroke(s) = e { s.reach() } else { 0. }).fold(0., f64::max)
    }
    pub fn translucent(&self) -> bool {
        self.entries.iter().any(|e| match e {
            PaintEntry::Fill(f) => f.paint.rgb().is_some_and(|c| c.rgba[3] < 1.),
            PaintEntry::Stroke(s) => s.paint.rgb().is_some_and(|c| c.rgba[3] < 1.)
                || s.ink_profile.as_deref().is_some_and(|ip| ip.stops().iter().any(|st| st.rgba[3] < 1. || st.flow < 1.)),
            PaintEntry::Opaque(_) => false,
        })
    }
    pub fn paints_like(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len() && self.entries.iter().zip(&other.entries).all(|entries| match entries {
            (PaintEntry::Stroke(a), PaintEntry::Stroke(b)) => *a == Stroke { width: a.width, profile: a.profile.clone(), ..b.clone() },
            (a, b) => a == b,
        })
    }
    pub fn strokes(&self) -> impl Iterator<Item = &Stroke> {
        self.entries.iter().filter_map(|e| if let PaintEntry::Stroke(s) = e { Some(s) } else { None })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ShapeKind { Rectangle { radii: [f64; 4] }, Ellipse, Polygon { corners: u32 }, Star { points: u32, inner: f64 } }
impl ShapeKind {
    pub const MAX_CORNERS: u32 = 100;
    pub fn valid(&self) -> bool {
        match *self {
            Self::Rectangle { radii } => radii.iter().all(|r| r.is_finite() && *r >= 0.),
            Self::Ellipse => true,
            Self::Polygon { corners } => (3..=Self::MAX_CORNERS).contains(&corners),
            Self::Star { points, inner } => (3..=Self::MAX_CORNERS).contains(&points) && inner > 0. && inner <= 1.,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveShape { pub kind: ShapeKind, pub center: [f64; 2], pub size: [f64; 2], pub rotation: f64 }
const ARC: f64 = 0.552_284_749_830_793_4;
impl LiveShape {
    pub fn geometry(&self) -> Result<PathGeometry, &'static str> {
        let [w, h] = self.size.map(|v| v * 0.5);
        let (sin, cos) = self.rotation.sin_cos();
        let place = |p: [f64; 2]| [self.center[0] + p[0] * cos - p[1] * sin, self.center[1] + p[0] * sin + p[1] * cos];
        let turn = |v: [f64; 2]| [v[0] * cos - v[1] * sin, v[0] * sin + v[1] * cos];
        if !self.kind.valid() { return Err("Invalid live shape"); }
        let around = |count: u32, radius: &dyn Fn(u32) -> f64| (0..count).map(|i| {
            let angle = -std::f64::consts::FRAC_PI_2 + std::f64::consts::TAU * f64::from(i) / f64::from(count);
            let r = radius(i);
            Anchor::corner(place([w * r * angle.cos(), h * r * angle.sin()]))
        }).collect::<Vec<_>>();
        let anchors: Vec<Anchor> = match self.kind {
            ShapeKind::Polygon { corners } => around(corners, &|_| 1.),
            ShapeKind::Star { points, inner } => around(points * 2, &|i| if i % 2 == 0 { 1. } else { inner }),
            ShapeKind::Ellipse => [([0., -h], [w, 0.]), ([w, 0.], [0., h]), ([0., h], [-w, 0.]), ([-w, 0.], [0., -h])].into_iter()
                .map(|(p, t)| Anchor::new(place(p), turn([-t[0] * ARC, -t[1] * ARC]), turn([t[0] * ARC, t[1] * ARC]), AnchorKind::SYMMETRIC)).collect(),
            ShapeKind::Rectangle { radii } => {
                let limit = w.min(h).max(0.);
                let corners = [[-w, -h], [w, -h], [w, h], [-w, h]];
                let mut anchors = Vec::with_capacity(8);
                for (i, corner) in corners.into_iter().enumerate() {
                    let r = radii[i].clamp(0., limit);
                    if r == 0. { anchors.push(Anchor::corner(place(corner))); continue; }
                    let (previous, next) = (corners[(i + 3) % 4], corners[(i + 1) % 4]);
                    let toward = |from: [f64; 2]| { let d = [from[0] - corner[0], from[1] - corner[1]]; let l = d[0].hypot(d[1]); [corner[0] + d[0] / l * r, corner[1] + d[1] / l * r] };
                    let (start, end) = (toward(previous), toward(next));
                    let handle = |from: [f64; 2]| turn([(corner[0] - from[0]) * ARC, (corner[1] - from[1]) * ARC]);
                    anchors.push(Anchor::new(place(start), [0.; 2], handle(start), AnchorKind::SMOOTH));
                    anchors.push(Anchor::new(place(end), handle(end), [0.; 2], AnchorKind::SMOOTH));
                }
                anchors
            }
        };
        PathGeometry::new(vec![Subpath::new(&anchors, true)])
    }
    pub fn transformed(&self, affine: Affine64) -> Option<Self> {
        let [a, b, c, d, _, _] = affine.0;
        let (sin, cos) = self.rotation.sin_cos();
        let map = |v: [f64; 2]| [a * v[0] + c * v[1], b * v[0] + d * v[1]];
        let (u, v) = (map([cos, sin]), map([-sin, cos]));
        let (su, sv) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
        if su == 0. || sv == 0. || (u[0] * v[0] + u[1] * v[1]).abs() > 1e-9 * su * sv { return None; }
        let flipped = u[0] * v[1] - u[1] * v[0] < 0.;
        let kind = match self.kind {
            ShapeKind::Rectangle { radii } if radii.iter().any(|r| *r > 0.) && (su - sv).abs() > 1e-9 * su.max(sv) => return None,
            ShapeKind::Rectangle { radii: [r0, r1, r2, r3] } => ShapeKind::Rectangle { radii: if flipped { [r3, r2, r1, r0] } else { [r0, r1, r2, r3] }.map(|r| r * su) },
            kind => kind,
        };
        let turned = if flipped && matches!(kind, ShapeKind::Polygon { .. } | ShapeKind::Star { .. }) { std::f64::consts::PI } else { 0. };
        Some(Self { kind, center: affine.map(self.center), size: [self.size[0] * su, self.size[1] * sv], rotation: u[1].atan2(u[0]) + turned })
    }
    pub fn projected(&self, map: crate::Projective, tolerance: f64) -> Option<(PathGeometry, Option<Self>)> {
        if !self.kind.valid() || !(self.size[0] > 0. && self.size[1] > 0. && self.size[0].is_finite() && self.size[1].is_finite()) {
            return None;
        }
        if self.kind == ShapeKind::Ellipse {
            let [rx, ry] = self.size.map(|v| v * 0.5);
            let (sin, cos) = self.rotation.sin_cos();
            let h = map.wide();
            let col = |a: [f64; 3]| [0, 3, 6].map(|r| h[r] * a[0] + h[r + 1] * a[1] + h[r + 2] * a[2]);
            let t0 = col([rx * cos, rx * sin, 0.]);
            let t1 = col([-ry * sin, ry * cos, 0.]);
            let t2 = col([self.center[0], self.center[1], 1.]);
            let q22 = t0[2] * t0[2] + t1[2] * t1[2] - t2[2] * t2[2];
            if !(t2[2] > 0. && q22 < -1e-12 * t2[2] * t2[2]) { return None; }
            let mx = (t0[0] * t0[2] + t1[0] * t1[2] - t2[0] * t2[2]) / q22;
            let my = (t0[1] * t0[2] + t1[1] * t1[2] - t2[1] * t2[2]) / q22;
            let shift = |t: [f64; 3]| [t[0] - mx * t[2], t[1] - my * t[2]];
            let [u0, u1, u2] = [shift(t0), shift(t1), shift(t2)];
            let inv_s = -1. / q22;
            let s00 = (u0[0] * u0[0] + u1[0] * u1[0] - u2[0] * u2[0]) * inv_s;
            let s01 = (u0[0] * u0[1] + u1[0] * u1[1] - u2[0] * u2[1]) * inv_s;
            let s11 = (u0[1] * u0[1] + u1[1] * u1[1] - u2[1] * u2[1]) * inv_s;
            let (tr, diff) = (0.5 * (s00 + s11), 0.5 * (s00 - s11));
            let rad = diff.hypot(s01);
            let (l1, l2) = (tr + rad, tr - rad);
            if !(l2 > 0. && l1.is_finite() && l2.is_finite()) { return None; }
            let ellipse = Self {
                kind: ShapeKind::Ellipse,
                center: [mx, my],
                size: [2. * l1.sqrt(), 2. * l2.sqrt()],
                rotation: 0.5 * s01.atan2(diff),
            };
            return Some((ellipse.geometry().ok()?, Some(ellipse)));
        }
        let flat = self.geometry().ok()?;
        let tol = tolerance.max(1e-3);
        let mut subpaths = Vec::with_capacity(flat.subpaths().len());
        for subpath in flat.subpaths() {
            let mut anchors = Vec::new();
            let count = subpath.segment_count();
            for (index, seg) in subpath.segments().enumerate() {
                let from = map.map_f64(seg.from)?;
                let to = map.map_f64(seg.to)?;
                if anchors.is_empty() { anchors.push(Anchor::corner(from)); }
                if seg.is_line() {
                    if !subpath.closed || index + 1 < count { anchors.push(Anchor::corner(to)); }
                } else {
                    let mid_f = seg.point(0.5);
                    let mid_m = map.map_f64(mid_f)?;
                    let dist = |a: [f64; 2], b: [f64; 2]| (b[0] - a[0]).hypot(b[1] - a[1]);
                    let avg = |a: [f64; 2], b: [f64; 2]| [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5];
                    let scale = (dist(from, to) / dist(seg.from, seg.to).max(1e-9))
                        .max(dist(mid_m, avg(from, to)) / dist(mid_f, avg(seg.from, seg.to)).max(1e-9));
                    let face_tol = (0.5 * tol / scale.max(1e-6)).max(1e-6);
                    let mut ok = true;
                    seg.flatten(face_tol, |p, _| match map.map_f64(p) {
                        Some(q) => anchors.push(Anchor::corner(q)),
                        None => ok = false,
                    });
                    if !ok { return None; }
                    if subpath.closed && index + 1 == count { anchors.pop(); }
                }
            }
            if anchors.len() < 3 { return None; }
            subpaths.push(Subpath::new(&anchors, subpath.closed));
        }
        Some((PathGeometry::new(subpaths).ok()?, None))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PathItem {
    pub id: ItemId,
    pub geometry: Arc<PathGeometry>,
    pub style: Arc<Style>,
    pub fill_rule: FillRule,
    pub hidden: bool,
    pub locked: bool,
    pub name: Option<Arc<str>>,
    pub shape: Option<Arc<LiveShape>>,
    pub balloon: Option<Arc<super::text::BalloonRecipe>>,
    pub clip: Option<Arc<(PathGeometry, FillRule)>>,
    pub unknown: Unknown,
}
impl PathItem {
    pub fn new(id: ItemId, geometry: Arc<PathGeometry>, style: Arc<Style>) -> Self {
        Self { id, geometry, style, fill_rule: FillRule::NonZero, hidden: false, locked: false, name: None, shape: None, balloon: None, clip: None, unknown: None }
    }
    pub fn bounds(&self) -> [f64; 4] {
        let [x0, y0, x1, y1] = self.geometry.hull();
        let reach = self.style.reach();
        [x0 - reach, y0 - reach, x1 + reach, y1 + reach]
    }
    pub fn pickable(&self) -> bool { !self.hidden && !self.locked }
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.0 == 0 || self.id.0 == u64::MAX { return Err("A path requires a valid identity"); }
        if self.geometry.anchor_count() > crate::package::vector_records::MAX_PATH_ANCHORS { return Err("Path geometry exceeds anchor admission"); }
        if self.name.as_deref().is_some_and(|n| n.len() > super::MAX_NAME_BYTES) { return Err("Path name exceeds admission"); }
        if self.style.entries.len() > crate::package::vector_records::MAX_RECORDS { return Err("Path style exceeds admission"); }
        if let Some(clip) = &self.clip {
            if clip.0.anchor_count() > crate::package::vector_records::MAX_PATH_ANCHORS { return Err("Path clip exceeds anchor admission"); }
            if !clip.0.subpaths().iter().all(|s| s.closed) { return Err("Path clip must be closed"); }
        }
        for stroke in self.style.strokes() {
            stroke.validate()?;
            if let Some(profile) = &stroke.profile { profile.validate_for(self.geometry.segment_count())?; }
            if let Some(ink) = &stroke.ink_profile { ink.validate_for(self.geometry.segment_count())?; }
        }
        Ok(())
    }
    pub fn hit(&self, point: [f64; 2], slop: f64) -> bool {
        let [x0, y0, x1, y1] = self.bounds();
        if self.hidden || point[0] < x0 - slop || point[1] < y0 - slop || point[0] > x1 + slop || point[1] > y1 + slop { return false; }
        let tolerance = (slop * 0.25).max(0.05);
        if let Some(clip) = &self.clip && !geometry_winds(&clip.0, clip.1, point, tolerance) { return false; }
        self.style.entries.iter().any(|entry| match entry {
            PaintEntry::Fill(_) => self.winds(point, tolerance),
            PaintEntry::Stroke(stroke) => stroke.width > 0. && self.touches(point, stroke, slop, tolerance),
            PaintEntry::Opaque(_) => false,
        })
    }
    pub fn hit_transformed(&self, transform: Affine64, inverse: Affine64, point: [f64; 2], slop: f64) -> bool {
        if transform.is_identity() { return self.hit(point, slop); }
        let [x0, y0, x1, y1] = transform.map_bounds(self.bounds());
        if self.hidden || point[0] < x0 - slop || point[1] < y0 - slop || point[0] > x1 + slop || point[1] > y1 + slop { return false; }
        let local = inverse.map(point);
        let scale = transform.max_scale().max(1e-6);
        let tolerance = (slop * 0.25 / scale).clamp(0.01, 0.05);
        if let Some(clip) = &self.clip && !geometry_winds(&clip.0, clip.1, local, tolerance) { return false; }
        self.style.entries.iter().any(|entry| match entry {
            PaintEntry::Fill(_) => self.winds(local, tolerance) || (slop > 0. && self.near_fill_edge(transform, point, slop, tolerance)),
            PaintEntry::Stroke(stroke) => stroke.width > 0. && rings_hit(&self.stroke_outline(stroke, tolerance), |p| transform.map(p), point, slop),
            PaintEntry::Opaque(_) => false,
        })
    }
    fn near_fill_edge(&self, transform: Affine64, point: [f64; 2], slop: f64, tolerance: f64) -> bool {
        for subpath in self.geometry.subpaths() {
            let start = transform.map(subpath.anchor(0).point());
            let mut last = start;
            let mut hit = false;
            for segment in subpath.segments() {
                segment.flatten(tolerance, |p, _| {
                    let next = transform.map(p);
                    if point_segment_distance(point, last, next) <= slop { hit = true; }
                    last = next;
                });
                if hit { return true; }
            }
            if point_segment_distance(point, last, start) <= slop { return true; }
        }
        false
    }
    /// Whether a click at `point` lands inside this path's fill, or inside it
    /// when every subpath is closed.
    pub fn encloses(&self, point: [f64; 2], tolerance: f64) -> bool {
        let [x0, y0, x1, y1] = self.geometry.hull();
        let filled = self.style.entries.iter().any(|entry| matches!(entry, PaintEntry::Fill(_)));
        !self.hidden && (filled || self.geometry.subpaths().iter().all(|s| s.closed && s.segment_count() > 1))
            && point[0] >= x0 && point[0] <= x1 && point[1] >= y0 && point[1] <= y1 && self.winds(point, tolerance)
    }
    fn winds(&self, point: [f64; 2], tolerance: f64) -> bool {
        geometry_winds(&self.geometry, self.fill_rule, point, tolerance)
    }
    pub fn stroke_outline(&self, stroke: &Stroke, tolerance: f64) -> Vec<Vec<[f64; 2]>> {
        outline::outline(self, stroke, tolerance)
    }
    pub fn visual_bounds(&self) -> [f64; 4] {
        let mut bounds: Option<[f64; 4]> = None;
        let mut include = |p: [f64; 2]| bounds = Some(union(bounds, [p[0], p[1], p[0], p[1]]));
        for entry in self.style.entries.iter() {
            match entry {
                PaintEntry::Fill(_) => for subpath in self.geometry.subpaths() {
                    include(subpath.anchor(0).point());
                    for segment in subpath.segments() { segment.flatten(0.01, |p, _| include(p)); }
                },
                PaintEntry::Stroke(stroke) if stroke.width > 0. => {
                    if stroke.cap == Cap::Round && stroke.join == Join::Round {
                        outline::capsules(self, stroke, 0.01, |a, b| {
                            for disk in [a, b] {
                                include([disk.p[0] - disk.r, disk.p[1] - disk.r]);
                                include([disk.p[0] + disk.r, disk.p[1] + disk.r]);
                            }
                            false
                        });
                    } else { for p in self.stroke_outline(stroke, 0.01).into_iter().flatten() { include(p); } }
                },
                _ => {},
            }
        }
        bounds.unwrap_or_else(|| self.geometry.hull())
    }
    pub fn visual_bounds_transformed(&self, transform: Affine64) -> [f64; 4] {
        if transform.is_identity() { return self.visual_bounds(); }
        let mut bounds: Option<[f64; 4]> = None;
        let mut include = |p: [f64; 2]| {
            let p = transform.map(p);
            bounds = Some(union(bounds, [p[0], p[1], p[0], p[1]]));
        };
        let tolerance = (0.01 / transform.max_scale().max(1.)).max(1e-4);
        for entry in self.style.entries.iter() {
            match entry {
                PaintEntry::Fill(_) => for subpath in self.geometry.subpaths() {
                    include(subpath.anchor(0).point());
                    for segment in subpath.segments() { segment.flatten(tolerance, |p, _| include(p)); }
                },
                PaintEntry::Stroke(stroke) if stroke.width > 0. => {
                    for p in self.stroke_outline(stroke, tolerance).into_iter().flatten() { include(p); }
                }
                _ => {},
            }
        }
        bounds.unwrap_or_else(|| transform.map_bounds(self.geometry.hull()))
    }
    fn touches(&self, point: [f64; 2], stroke: &Stroke, slop: f64, tolerance: f64) -> bool {
        if stroke.cap == Cap::Round && stroke.join == Join::Round {
            return outline::capsules(self, stroke, tolerance.min(0.05), |a, b| outline::capsule_distance(point, a, b) <= slop);
        }
        rings_hit(&self.stroke_outline(stroke, tolerance.min(0.05)), |p| p, point, slop)
    }
    #[inline]
    pub fn transformed(&self, affine: Affine64, scale_widths: bool) -> Result<Self, &'static str> {
        let balloon = self.balloon.as_ref().map(|balloon| balloon.transformed(affine).map(Arc::new).ok_or("Invalid balloon transform")).transpose()?;
        let (geometry, fill_rule) = match &balloon {
            Some(balloon) if !affine.is_similarity() => balloon.evaluate()?,
            _ => (self.geometry.transformed(|p| affine.map(p))?, self.fill_rule),
        };
        let clip = match &self.clip {
            Some(c) => Some(Arc::new((c.0.transformed(|p| affine.map(p))?, c.1))),
            None => None,
        };
        let [a, b, c, d, _, _] = affine.0;
        let determinant = a * d - b * c;
        let scale = if scale_widths { determinant.abs().sqrt() } else { 1. };
        let mirror = |stroke: &Stroke| stroke.profile.as_ref().filter(|_| determinant < 0.).and_then(|profile| profile.mirrored()).map(Arc::new);
        let moved = Self {
            id: self.id,
            geometry: Arc::new(geometry),
            style: self.style.clone(),
            fill_rule,
            hidden: self.hidden,
            locked: self.locked,
            name: self.name.clone(),
            shape: self.shape.as_ref().and_then(|shape| shape.transformed(affine)).map(Arc::new),
            balloon,
            clip,
            unknown: retained(&self.unknown, true),
        };
        if scale == 1. && self.style.strokes().all(|stroke| mirror(stroke).is_none()) { return Ok(moved); }
        let entries = self.style.entries.iter().map(|entry| match entry {
            PaintEntry::Stroke(stroke) => PaintEntry::Stroke(Stroke { width: stroke.width * scale, profile: mirror(stroke).or_else(|| stroke.profile.clone()), ..stroke.clone() }),
            other => other.clone(),
        }).collect();
        Ok(moved.with_style(Arc::new(Style::new(entries))))
    }
    pub fn with_geometry(&self, geometry: Arc<PathGeometry>) -> Self {
        Self { geometry, shape: None, balloon: None, unknown: retained(&self.unknown, true), ..self.clone() }
    }
    pub fn with_shape(&self, shape: LiveShape) -> Result<Self, &'static str> {
        let geometry = Arc::new(shape.geometry()?);
        let style = if self.style.strokes().any(|s| s.ink_profile.is_some()) {
            for s in self.style.strokes() { if let Some(ip) = &s.ink_profile { ip.validate_for(self.geometry.segment_count())?; } }
            self.restyled_profiles(geometry.segment_count(), |p| Some(p.clone()), |ip| remap_ink_to_geometry(&self.geometry, &geometry, ip))?
        } else { self.style.clone() };
        Ok(Self { shape: Some(Arc::new(shape)), balloon: None, style, ..self.with_geometry(geometry) })
    }
    pub fn detached(&self, slots: bool) -> Self {
        let keep = |unknown: &Unknown| -> Unknown {
            let kept: Vec<_> = unknown.iter().flat_map(|u| u.iter()).filter(|p| !matches!(p.tag >> 2 & 3, 1 | 3) && (!slots || p.tag >> 2 & 3 != 2)).cloned().collect();
            (!kept.is_empty()).then(|| kept.into())
        };
        let paint = |paint: &Paint| match paint {
            Paint::Color { color, unknown } => Some(Paint::Color { color: *color, unknown: keep(unknown) }),
            Paint::Gradient { gradient, unknown } => Some(Paint::Gradient { gradient: gradient.clone(), unknown: keep(unknown) }),
            Paint::Opaque(_) => None,
        };
        let entries = self.style.entries.iter().filter_map(|entry| match entry {
            PaintEntry::Fill(fill) => Some(PaintEntry::Fill(Fill { paint: paint(&fill.paint)?, unknown: keep(&fill.unknown) })),
            PaintEntry::Stroke(stroke) => Some(PaintEntry::Stroke(Stroke { paint: paint(&stroke.paint)?, unknown: keep(&stroke.unknown), ..stroke.clone() })),
            PaintEntry::Opaque(_) => None,
        }).collect();
        Self { unknown: keep(&self.unknown), style: Arc::new(Style::new(entries)), ..self.clone() }
    }
    pub fn with_style(&self, style: Arc<Style>) -> Self {
        Self { style, unknown: retained(&self.unknown, true), ..self.clone() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    Path(PathItem),
    Text(Box<super::text::TextItem>),
    Group(super::text::GroupItem),
    Opaque(OpaqueRecord),
    End,
}
impl Record {
    pub fn path(&self) -> Option<&PathItem> { if let Self::Path(p) = self { Some(p) } else { None } }
    pub fn text(&self) -> Option<&super::text::TextItem> { if let Self::Text(t) = self { Some(t) } else { None } }
    pub fn group(&self) -> Option<&super::text::GroupItem> { if let Self::Group(g) = self { Some(g) } else { None } }
    fn draws_like(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Path(a), Self::Path(b)) => Arc::ptr_eq(&a.geometry, &b.geometry) && Arc::ptr_eq(&a.style, &b.style) && a.fill_rule == b.fill_rule && a.hidden == b.hidden && a.clip == b.clip,
            (Self::Text(a), Self::Text(b)) => a.placement == b.placement && a.hidden == b.hidden && a.steps == b.steps && a.media == b.media && a.state().same_drawing(b.state()),
            _ => self == other,
        }
    }
    pub fn id(&self) -> Option<ItemId> {
        match self {
            Self::Path(p) => Some(p.id),
            Self::Text(t) => Some(t.id),
            Self::Group(g) => Some(g.id),
            Self::Opaque(o) if o.id != 0 => Some(ItemId(o.id)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChunkSummary { pub bounds: Option<[f64; 4]>, pub paths: u32, pub anchors: u64, pub opaque: u32, pub next_item: u64, pub newer_required: bool, pub has_texts: bool, pub has_text_links: bool, pub has_unset_texts: bool, pub has_protected: bool, pub max_slot: Option<u64> }
impl ChunkSummary {
    fn of(records: &[Record]) -> Self {
        let mut summary = Self::default();
        let mut highest = 0;
        for record in records {
            match record {
                Record::Path(path) => {
                    summary.paths += 1;
                    summary.anchors += path.geometry.anchor_count() as u64;
                    if !path.hidden { summary.bounds = Some(union(summary.bounds, path.bounds())); }
                    summary.newer_required |= path_uses_newer_required(path);
                    let (ref_id, slot) = path.references();
                    highest = highest.max(path.id.0).max(ref_id);
                    summary.max_slot = summary.max_slot.max(slot);
                }
                Record::Text(text) => {
                    summary.newer_required = true;
                    summary.has_texts = true;
                    summary.has_text_links |= !text.links.is_empty();
                    summary.has_unset_texts |= text.is_unset();
                    summary.has_protected |= text.state.is_settled();
                    let (ref_id, slot) = text_references(text);
                    highest = highest.max(text.id.0).max(ref_id);
                    summary.max_slot = summary.max_slot.max(slot);
                }
                Record::Group(group) => {
                    summary.newer_required = true;
                    let (ref_id, slot) = group_references(group);
                    highest = highest.max(group.id.0).max(ref_id);
                    summary.max_slot = summary.max_slot.max(slot);
                }
                Record::Opaque(opaque) => {
                    summary.opaque += 1;
                    let (prop_id, slot) = properties_references(&opaque.properties, 0);
                    summary.has_protected |= prop_id > 0;
                    highest = highest.max(opaque.id).max(prop_id);
                    summary.max_slot = summary.max_slot.max(slot);
                }
                Record::End => {}
            }
        }
        summary.next_item = highest.saturating_add(1);
        summary
    }
}
fn unknown_has_required(unknown: &Unknown) -> bool {
    unknown.iter().flat_map(|u| u.iter()).any(|p| p.tag & IGNORABLE == 0)
}
fn paint_uses_newer_required(paint: &Paint) -> bool {
    match paint {
        Paint::Color { unknown, .. } => unknown_has_required(unknown),
        Paint::Gradient { .. } => true,
        Paint::Opaque(opaque) => opaque.kind & IGNORABLE == 0,
    }
}
fn path_uses_newer_required(path: &PathItem) -> bool {
    if path.clip.is_some() || unknown_has_required(&path.unknown) { return true; }
    let mut open = 0u32;
    for entry in path.style.entries.iter() {
        match entry {
            PaintEntry::Fill(fill) if open == 0 => if paint_uses_newer_required(&fill.paint) || unknown_has_required(&fill.unknown) { return true; },
            PaintEntry::Stroke(stroke) if open == 0 => if stroke.ink_profile.is_some() || paint_uses_newer_required(&stroke.paint) || unknown_has_required(&stroke.unknown) { return true; },
            PaintEntry::Opaque(opaque) => {
                if opaque.kind == 0 { open = open.saturating_sub(1); }
                else {
                    if open == 0 && opaque.kind & IGNORABLE == 0 { return true; }
                    if opaque.kind & PARENT != 0 { open += 1; }
                }
            }
            _ => {}
        }
    }
    false
}
fn chunks_use_newer_required(chunks: &[Resource<VectorChunk>]) -> bool {
    let mut open = 0i64;
    for chunk in chunks {
        if chunk.summary().newer_required { return true; }
        if chunk.nesting.shallowest_required_opaque.is_some_and(|depth| open + depth == 0) { return true; }
        open += chunk.nesting.net;
    }
    false
}
fn geometry_winds(geometry: &PathGeometry, fill_rule: FillRule, point: [f64; 2], tolerance: f64) -> bool {
    let mut winding = 0i32;
    let mut cross = |a: [f64; 2], b: [f64; 2]| {
        if (a[1] <= point[1]) == (b[1] <= point[1]) { return; }
        let side = (b[0] - a[0]) * (point[1] - a[1]) - (point[0] - a[0]) * (b[1] - a[1]);
        if (side > 0.) == (b[1] > a[1]) { winding += if b[1] > a[1] { 1 } else { -1 }; }
    };
    for subpath in geometry.subpaths() {
        let start = subpath.anchor(0).point();
        let mut last = start;
        for segment in subpath.segments() { segment.flatten(tolerance, |p, _| { cross(last, p); last = p; }); }
        cross(last, start);
    }
    match fill_rule { FillRule::NonZero => winding != 0, FillRule::EvenOdd => winding % 2 != 0 }
}
fn point_segment_distance(point: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let length = d[0] * d[0] + d[1] * d[1];
    let t = if length > 0. { (((point[0] - a[0]) * d[0] + (point[1] - a[1]) * d[1]) / length).clamp(0., 1.) } else { 0. };
    (a[0] + d[0] * t - point[0]).hypot(a[1] + d[1] * t - point[1])
}
fn rings_hit(rings: &[Vec<[f64; 2]>], map: impl Fn([f64; 2]) -> [f64; 2], point: [f64; 2], slop: f64) -> bool {
    let mut winding = 0i32;
    for ring in rings {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let (a, b) = (map(*a), map(*b));
            if point_segment_distance(point, a, b) <= slop { return true; }
            if (a[1] <= point[1]) != (b[1] <= point[1]) {
                let d = [b[0] - a[0], b[1] - a[1]];
                let side = d[0] * (point[1] - a[1]) - (point[0] - a[0]) * d[1];
                if (side > 0.) == (b[1] > a[1]) { winding += if b[1] > a[1] { 1 } else { -1 }; }
            }
        }
    }
    winding != 0
}
fn varuint(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at)?;
        *at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 { return Some(value); }
    }
    None
}
fn references_in(class: u64, value: &[u8], depth: u32) -> (u64, Option<u64>) {
    let mut at = 0;
    let (mut highest, mut slot) = (0u64, None::<u64>);
    match class {
        1 => while let Some(id) = varuint(value, &mut at) { highest = highest.max(id); },
        2 => while let Some(index) = varuint(value, &mut at) { slot = slot.max(Some(index)); },
        3 if depth < 64 => while let Some(kind) = varuint(value, &mut at) {
            if kind == 0 { continue; }
            let (Some(id), Some(length)) = (varuint(value, &mut at), varuint(value, &mut at)) else { break };
            let Some(properties) = value.get(at..at.saturating_add(length as usize)) else { break };
            at += properties.len();
            let (nested_id, nested_slot) = properties_references(properties, depth + 1);
            highest = highest.max(id).max(nested_id);
            slot = slot.max(nested_slot);
        },
        _ => {}
    }
    (highest, slot)
}
fn properties_references(properties: &[u8], depth: u32) -> (u64, Option<u64>) {
    let mut at = 0;
    let (mut highest, mut slot) = (0u64, None::<u64>);
    while let (Some(tag), Some(length)) = (varuint(properties, &mut at), varuint(properties, &mut at)) {
        let Some(value) = properties.get(at..at.saturating_add(length as usize)) else { break };
        at += value.len();
        let (nested_id, nested_slot) = references_in(tag >> 2 & 3, value, depth);
        highest = highest.max(nested_id);
        slot = slot.max(nested_slot);
    }
    (highest, slot)
}
fn unknown_references(unknown: &Unknown) -> (u64, Option<u64>) {
    unknown.iter().flat_map(|u| u.iter()).fold((0, None), |(hi, slot), p| {
        let (next_hi, next_slot) = references_in(p.tag >> 2 & 3, &p.value, 0);
        (hi.max(next_hi), slot.max(next_slot))
    })
}
impl OpaqueRecord {
    fn references(&self) -> (u64, Option<u64>) {
        let (hi, slot) = properties_references(&self.properties, 0);
        (self.id.max(hi), slot)
    }
}
fn merge_refs((a, sa): (u64, Option<u64>), (b, sb): (u64, Option<u64>)) -> (u64, Option<u64>) { (a.max(b), sa.max(sb)) }
pub(crate) fn paint_entry_references(entry: &PaintEntry) -> (u64, Option<u64>) {
    let paint = |paint: &Paint| match paint {
        Paint::Color { unknown, .. } | Paint::Gradient { unknown, .. } => unknown_references(unknown),
        Paint::Opaque(record) => record.references(),
    };
    match entry {
        PaintEntry::Fill(fill) => merge_refs(paint(&fill.paint), unknown_references(&fill.unknown)),
        PaintEntry::Stroke(stroke) => merge_refs(paint(&stroke.paint), unknown_references(&stroke.unknown)),
        PaintEntry::Opaque(record) => record.references(),
    }
}
pub(crate) fn steps_references(steps: Option<&Arc<super::text::StepList>>) -> (u64, Option<u64>) {
    steps.iter().flat_map(|s| s.entries.iter()).map(|entry| match entry {
        super::text::StepEntry::Paint(p) => paint_entry_references(p),
        super::text::StepEntry::Contents { unknown } | super::text::StepEntry::Map { unknown, .. } => unknown_references(unknown),
    }).fold((0, None), merge_refs)
}
fn unknown_text_references(text: &super::text::TextItem) -> (u64, Option<u64>) {
    merge_refs(steps_references(text.steps.as_ref()), unknown_references(&text.unknown))
}
fn text_references(text: &super::text::TextItem) -> (u64, Option<u64>) {
    let link_hi = text.links.iter().map(|id| id.0).max().unwrap_or(0);
    let slot_hi = text.media.iter().copied().chain([text.story_slot, text.result_slot]).map(|s| s as u64).max();
    merge_refs(unknown_text_references(text), (link_hi, slot_hi))
}
fn group_references(group: &super::text::GroupItem) -> (u64, Option<u64>) {
    merge_refs(steps_references(group.steps.as_ref()), unknown_references(&group.unknown))
}
impl PathItem {
    fn references(&self) -> (u64, Option<u64>) {
        self.style.entries.iter().map(paint_entry_references).fold(unknown_references(&self.unknown), merge_refs)
    }
}
pub fn union(a: Option<[f64; 4]>, b: [f64; 4]) -> [f64; 4] {
    a.map_or(b, |a| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])
}
pub fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool { a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3] }

const DUPLICATE: &str = "Duplicate item identity";
const UNBALANCED: &str = "Unbalanced end marker";
const CONTAINED: &str = "Contents of unknown containers stay uninterpreted";
const REPLACED: &str = "A replaced path keeps its identity and place";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VectorValidateError {
    NestingLimit,
    Invalid(&'static str),
}
impl VectorValidateError {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::NestingLimit => "Vector nesting exceeds 64",
            Self::Invalid(msg) => msg,
        }
    }
}

fn stream_wire_depth(data: &[u8], level: u32) -> (u32, bool) {
    let limit = super::text::MAX_TEXT_DEPTH;
    if level > limit { return (0, true); }
    let (mut at, mut open, mut best, mut over) = (0usize, 0u32, 0u32, false);
    while let Some(kind) = varuint(data, &mut at) {
        if kind == 0 { open = open.saturating_sub(1); continue; }
        let (Some(_), Some(len)) = (varuint(data, &mut at), varuint(data, &mut at)) else { break };
        let Some(props) = data.get(at..at.saturating_add(len as usize)) else { break };
        at += props.len();
        let (pd, po) = props_wire_depth(props, level);
        best = best.max(open.saturating_add(pd));
        over |= po;
        if kind & PARENT != 0 {
            open = open.saturating_add(1);
            best = best.max(open);
            if open > limit { over = true; break; }
        }
    }
    (best, over)
}
fn props_wire_depth(data: &[u8], level: u32) -> (u32, bool) {
    let (mut at, mut best, mut over) = (0usize, 0u32, false);
    while let (Some(tag), Some(len)) = (varuint(data, &mut at), varuint(data, &mut at)) {
        let Some(value) = data.get(at..at.saturating_add(len as usize)) else { break };
        at += value.len();
        if tag >> 2 & 3 == 3 {
            let (sd, so) = stream_wire_depth(value, level.saturating_add(1));
            best = best.max(1u32.saturating_add(sd));
            over |= so;
        }
    }
    (best, over)
}
fn unknown_wire_depth(unknown: &Unknown, level: u32) -> (u32, bool) {
    unknown.iter().flat_map(|u| u.iter()).filter(|p| p.tag >> 2 & 3 == 3).fold((0u32, false), |(best, over), p| {
        let (sd, so) = stream_wire_depth(&p.value, level.saturating_add(1));
        (best.max(1u32.saturating_add(sd)), over | so)
    })
}
fn paint_entry_wire_depth(e: &PaintEntry, open: &mut u32, best: &mut u32, over: &mut bool) {
    let paint_depth = |paint: &Paint| -> (u32, bool) {
        let (d, o) = match paint {
            Paint::Color { unknown, .. } | Paint::Gradient { unknown, .. } => unknown_wire_depth(unknown, 2),
            Paint::Opaque(o) => props_wire_depth(&o.properties, 2),
        };
        (1u32.saturating_add(d), o)
    };
    match e {
        PaintEntry::Fill(f) => {
            let (pd, po) = paint_depth(&f.paint);
            let (ud, uo) = unknown_wire_depth(&f.unknown, 1);
            *best = (*best).max(open.saturating_add(pd.max(ud)));
            *over |= po | uo;
        }
        PaintEntry::Stroke(s) => {
            let (pd, po) = paint_depth(&s.paint);
            let (ud, uo) = unknown_wire_depth(&s.unknown, 1);
            *best = (*best).max(open.saturating_add(pd.max(ud)));
            *over |= po | uo;
        }
        PaintEntry::Opaque(o) if o.kind == 0 => *open = open.saturating_sub(1),
        PaintEntry::Opaque(o) => {
            let (pd, po) = props_wire_depth(&o.properties, 1);
            *best = (*best).max(open.saturating_add(pd));
            *over |= po;
            if o.kind & PARENT != 0 {
                *open = open.saturating_add(1);
                *best = (*best).max(*open);
                if *open > super::text::MAX_TEXT_DEPTH { *over = true; }
            }
        }
    }
}
fn entries_wire_depth<'a>(
    items: impl Iterator<Item = Result<&'a PaintEntry, &'a Unknown>>,
    present: bool,
    unknown: &Unknown,
) -> (u32, bool) {
    let (sd, so) = if !present { (0, false) } else {
        let (mut open, mut best, mut over) = (0u32, 0u32, false);
        for item in items {
            match item {
                Ok(p) => paint_entry_wire_depth(p, &mut open, &mut best, &mut over),
                Err(u) => {
                    let (ud, uo) = unknown_wire_depth(u, 1);
                    best = best.max(open.saturating_add(ud));
                    over |= uo;
                }
            }
        }
        (1u32.saturating_add(best), over)
    };
    let (ud, uo) = unknown_wire_depth(unknown, 0);
    (sd.max(ud), so | uo)
}
fn record_wire_depth(record: &Record) -> (u32, bool) {
    fn step_item(e: &super::text::StepEntry) -> Result<&PaintEntry, &Unknown> {
        match e {
            super::text::StepEntry::Paint(p) => Ok(p),
            super::text::StepEntry::Contents { unknown } | super::text::StepEntry::Map { unknown, .. } => Err(unknown),
        }
    }
    match record {
        Record::Path(p) => entries_wire_depth(p.style.entries.iter().map(Ok), !p.style.entries.is_empty(), &p.unknown),
        Record::Text(t) => entries_wire_depth(t.steps.iter().flat_map(|s| s.entries.iter()).map(step_item), t.steps.is_some(), &t.unknown),
        Record::Group(g) => entries_wire_depth(g.steps.iter().flat_map(|s| s.entries.iter()).map(step_item), g.steps.is_some(), &g.unknown),
        Record::Opaque(o) => props_wire_depth(&o.properties, 0),
        Record::End => (0, false),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Nesting {
    net: i64,
    low: i64,
    high: i64,
    peak: i64,
    deepest_known: Option<i64>,
    has_group: bool,
    has_opaque_parent: bool,
    local_over_64: bool,
    shallowest_required_opaque: Option<i64>,
}
impl Nesting {
    fn of(records: &[Record]) -> Self {
        let mut nesting = Self::default();
        for record in records {
            let (inner, over) = record_wire_depth(record);
            nesting.local_over_64 |= over;
            nesting.peak = nesting.peak.max(nesting.net.saturating_add(i64::from(inner)));
            match record {
                Record::Path(_) | Record::Text(_) => nesting.deepest_known = nesting.deepest_known.max(Some(nesting.net)),
                Record::Group(_) => {
                    nesting.has_group = true;
                    nesting.deepest_known = nesting.deepest_known.max(Some(nesting.net));
                    nesting.net += 1;
                    nesting.high = nesting.high.max(nesting.net);
                    nesting.peak = nesting.peak.max(nesting.net);
                }
                Record::Opaque(opaque) => {
                    if opaque.kind & IGNORABLE == 0 {
                        nesting.shallowest_required_opaque = Some(nesting.shallowest_required_opaque.map_or(nesting.net, |depth| depth.min(nesting.net)));
                    }
                    if opaque.kind & PARENT != 0 {
                        nesting.has_opaque_parent = true;
                        nesting.net += 1;
                        nesting.high = nesting.high.max(nesting.net);
                        nesting.peak = nesting.peak.max(nesting.net);
                    }
                }
                Record::End => { nesting.net -= 1; nesting.low = nesting.low.min(nesting.net); }
            }
        }
        nesting
    }
}

#[derive(Clone, Debug)]
pub struct VectorChunk {
    records: Box<[Record]>,
    summary: ChunkSummary,
    ids: Box<[(ItemId, u32)]>,
    nesting: Nesting,
    wire_bound: usize,
    local: Result<(), &'static str>,
    raw: OnceLock<Resource<[u8]>>,
    footprint: OnceLock<Footprint>,
}
#[derive(Clone, Debug)]
pub(crate) struct Footprint { pub bytes: usize, pub parts: Box<[(usize, usize)]> }
impl PartialEq for VectorChunk { fn eq(&self, other: &Self) -> bool { self.records == other.records } }
impl VectorChunk {
    pub fn new(records: Vec<Record>) -> Self {
        let summary = ChunkSummary::of(&records);
        let wire_bound = records.iter().map(record_wire_bound).fold(0usize, usize::saturating_add);
        let mut ids: Vec<(ItemId, u32)> = records.iter().enumerate().filter_map(|(index, record)| Some((record.id()?, index as u32))).collect();
        ids.sort_unstable();
        let local = records.iter().try_for_each(|r| match r {
            Record::Path(p) => p.validate(),
            Record::Text(t) => t.validate(),
            Record::Group(g) => g.validate(),
            Record::Opaque(_) | Record::End => Ok(()),
        }).and_then(|()| if ids.windows(2).any(|pair| pair[0].0 == pair[1].0) { Err(DUPLICATE) } else { Ok(()) });
        Self { nesting: Nesting::of(&records), wire_bound, records: records.into(), summary, ids: ids.into(), local, raw: OnceLock::new(), footprint: OnceLock::new() }
    }
    pub(crate) fn from_decoded(records: Vec<Record>, wire_peak: i64) -> Self {
        let mut chunk = Self::new(records);
        chunk.nesting.peak = chunk.nesting.peak.max(wire_peak);
        chunk
    }
    pub(crate) fn wire_peak(&self) -> i64 { self.nesting.peak }
    fn with_paths(&self, paths: Vec<(usize, PathItem)>) -> Result<Self, &'static str> {
        let mut records = self.records.to_vec();
        let mut local = self.local;
        for (index, path) in paths {
            if records.get(index).and_then(Record::path).is_none_or(|old| old.id != path.id) { return Err(REPLACED); }
            local = local.and_then(|()| path.validate());
            records[index] = Record::Path(path);
        }
        if self.local.is_err() { return Ok(Self::new(records)); }
        let wire_bound = records.iter().map(record_wire_bound).fold(0usize, usize::saturating_add);
        Ok(Self { nesting: Nesting::of(&records), summary: ChunkSummary::of(&records), wire_bound, records: records.into(), ids: self.ids.clone(), local, raw: OnceLock::new(), footprint: OnceLock::new() })
    }
    pub(crate) fn footprint(&self) -> &Footprint {
        fn unknown_wire(unknown: &Unknown) -> usize {
            unknown.iter().flat_map(|u| u.iter()).map(|p| 16 + p.value.len()).sum()
        }
        fn paint_wire(paint: &Paint) -> usize {
            match paint {
                Paint::Color { unknown, .. } => 36 + unknown_wire(unknown),
                Paint::Gradient { gradient, unknown } => 128 + gradient.stops.len() * 32 + unknown_wire(unknown),
                Paint::Opaque(o) => 24 + o.properties.len(),
            }
        }
        fn entry_wire(e: &PaintEntry) -> usize {
            match e {
                PaintEntry::Fill(f) => 16usize.saturating_add(paint_wire(&f.paint)).saturating_add(unknown_wire(&f.unknown)),
                PaintEntry::Stroke(s) => 64usize
                    .saturating_add(paint_wire(&s.paint))
                    .saturating_add(s.profile.as_ref().map_or(0, |p| 8 + p.knots().len() * 18))
                    .saturating_add(s.ink_profile.as_deref().map_or(0, InkProfile::wire_bound))
                    .saturating_add(unknown_wire(&s.unknown)),
                PaintEntry::Opaque(o) => 24 + o.properties.len(),
            }
        }
        fn steps_wire(steps: Option<&Arc<super::text::StepList>>) -> usize {
            steps.iter().flat_map(|s| s.entries.iter()).map(|e| match e {
                super::text::StepEntry::Paint(p) => entry_wire(p),
                super::text::StepEntry::Contents { unknown } => 16 + unknown_wire(unknown),
                super::text::StepEntry::Map { unknown, .. } => 128 + unknown_wire(unknown),
            }).sum()
        }
        self.footprint.get_or_init(|| {
            let mut bytes = 128 + std::mem::size_of_val(self.records());
            let mut parts = Vec::new();
            for record in self.records() {
                match record {
                    Record::Path(path) => {
                        let style_wire: usize = path.style.entries.iter().map(entry_wire).fold(0usize, usize::saturating_add);
                        bytes = bytes
                            .saturating_add(32 + path.geometry.subpaths().len() * 16 + path.geometry.anchor_count() * 32)
                            .saturating_add(path.clip.as_ref().map_or(0, |c| 16 + c.0.anchor_count() * 32))
                            .saturating_add(path.name.as_deref().map_or(0, |n| 8 + n.len()))
                            .saturating_add(usize::from(path.shape.is_some()) * 96)
                            .saturating_add(path.balloon.as_ref().map_or(0, |b| b.footprint()))
                            .saturating_add(unknown_wire(&path.unknown))
                            .saturating_add(style_wire);
                        parts.push((Arc::as_ptr(&path.geometry) as usize, 64 + std::mem::size_of_val(path.geometry.subpaths())));
                        parts.extend(path.geometry.subpaths().iter().flat_map(|s| s.runs()).map(|run| (run.as_ptr() as usize, run.len() * std::mem::size_of::<Anchor>())));
                        parts.push((Arc::as_ptr(&path.style) as usize, path.style.entries.iter().map(|e| std::mem::size_of::<PaintEntry>() + match e {
                            PaintEntry::Stroke(s) => s.profile.as_ref().map_or(0, |p| p.knots().len() * 32),
                            PaintEntry::Opaque(o) => o.properties.len(),
                            PaintEntry::Fill(_) => 0,
                        }).sum::<usize>()));
                        parts.extend(path.style.strokes().filter_map(|s| s.ink_profile.as_ref()).map(|ink| (
                            Arc::as_ptr(ink) as usize,
                            2 * std::mem::size_of::<usize>() + std::mem::size_of::<InkProfile>() + std::mem::size_of_val(ink.stops()),
                        )));
                    }
                    Record::Text(text) => {
                        bytes = bytes
                            .saturating_add(160 + text.frame_bytes.len() * 2 + text.media.len() * 10 + text.links.len() * 10)
                            .saturating_add(text.name.as_deref().map_or(0, |n| 8 + n.len()))
                            .saturating_add(steps_wire(text.steps.as_ref()))
                            .saturating_add(unknown_wire(&text.unknown));
                    }
                    Record::Group(group) => {
                        bytes = bytes
                            .saturating_add(128 + group.clip.as_ref().map_or(0, |c| 16 + c.0.anchor_count() * 32))
                            .saturating_add(group.name.as_deref().map_or(0, |n| 8 + n.len()))
                            .saturating_add(steps_wire(group.steps.as_ref()))
                            .saturating_add(unknown_wire(&group.unknown));
                    }
                    Record::Opaque(opaque) => bytes = bytes.saturating_add(24 + opaque.properties.len() * 2),
                    Record::End => bytes = bytes.saturating_add(1),
                }
            }
            Footprint { bytes, parts: parts.into() }
        })
    }
    pub fn encoded_len(&self) -> Option<usize> { self.raw.get().map(|bytes| bytes.len()) }
    #[cfg(test)]
    pub(crate) fn wire_bound(&self) -> usize { self.wire_bound }
    pub(crate) fn wire_len(&self) -> usize {
        self.raw.get_or_init(|| Resource::new(crate::package::vector_records::encode_chunk(self).into())).len()
    }
    pub(crate) fn fits_wire_limit(&self, limit: usize) -> bool {
        self.wire_bound <= limit || self.wire_len() <= limit
    }
    pub(crate) fn properties_fit(&self) -> bool {
        self.wire_bound <= crate::package::vector_records::MAX_PROPERTY_BYTES
            || self.records.iter().all(|r| {
                record_wire_bound(r) <= crate::package::vector_records::MAX_PROPERTY_BYTES
                    || crate::package::vector_records::record_properties_fit(r)
            })
    }
    pub(crate) fn set_wire_bytes(&self, bytes: Resource<[u8]>) {
        let _ = self.raw.set(bytes);
    }
    pub(crate) fn wire_bytes_if_ready(&self, id: super::PortableId) -> Option<Resource<[u8]>> {
        self.raw.get().map(|bytes| if bytes.id() == id { bytes.clone() } else { bytes.alias(id) })
    }
    pub(crate) fn wire_bytes(&self, id: super::PortableId) -> Resource<[u8]> {
        let bytes = self.raw.get_or_init(|| Resource::with_id(id, crate::package::vector_records::encode_chunk(self).into()));
        if bytes.id() == id { bytes.clone() } else { bytes.alias(id) }
    }
    pub fn records(&self) -> &[Record] { &self.records }
    pub fn summary(&self) -> &ChunkSummary { &self.summary }
    fn index_of(&self, id: ItemId) -> Option<usize> {
        let at = self.ids.partition_point(|(other, _)| *other < id);
        self.ids.get(at).filter(|(other, _)| *other == id).map(|(_, index)| *index as usize)
    }
    pub fn contains(&self, id: ItemId) -> bool { self.index_of(id).is_some() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position { pub chunk: u32, pub index: u32 }

#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    Image(super::Image),
    TextStory(Resource<[u8]>),
    TextResult(Resource<[u8]>),
    Resource(Arc<super::OpaqueResource>),
}

#[derive(Clone, Debug)]
pub struct VectorFallback {
    pub image: super::Image,
    pub affine: Affine64,
    pub anchor: Affine64,
    pub stale: bool,
}
impl PartialEq for VectorFallback {
    fn eq(&self, other: &Self) -> bool {
        self.image == other.image && self.affine == other.affine && self.anchor == other.anchor && self.stale == other.stale
    }
}

pub fn clear_fallback_image() -> super::Image {
    use crate::{color::{SampleDepth, source::{SourceChannels, SourceImage, SourceInterpretation}}, raster::TileBlob};
    type CompressedFallback = (Arc<[u8]>, Option<[u8; 32]>);
    static COMPRESSED: std::sync::LazyLock<CompressedFallback> = std::sync::LazyLock::new(|| {
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        };
        let bytes = vec![0; interpretation.descriptor().byte_len([crate::package::RASTER_TILE_SIZE; 2]).unwrap()];
        let tile = TileBlob::encode(interpretation.descriptor(), &bytes).unwrap();
        (tile.memory_compressed().unwrap().unwrap(), tile.encoded_fingerprint())
    });
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U8,
        profile: Default::default(),
        profile_assumed: false,
    };
    let (compressed, fingerprint) = &*COMPRESSED;
    let tile = Arc::new(
        TileBlob::from_verified_resource_with_encoded_fingerprint(
            super::PortableId::random(),
            interpretation.descriptor(),
            compressed.clone(),
            *fingerprint,
        )
        .unwrap(),
    );
    super::Image::new(Arc::new(SourceImage { extent: [1, 1], interpretation, tiles: [([0, 0], tile)].into(), resolution: None }))
}

fn make_anchor_resource(anchor: Affine64, unknown: &Unknown) -> Resource<[u8]> {
    Resource::new(crate::package::vector_records::encode_anchor(anchor, unknown).into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FallbackEffect { Keep, Stale, Discard }
impl FallbackEffect {
    fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Discard, _) | (_, Self::Discard) => Self::Discard,
            (Self::Stale, _) | (_, Self::Stale) => Self::Stale,
            _ => Self::Keep,
        }
    }
}
fn collect_item_refs(class: u64, value: &[u8], depth: u32, out: &mut Vec<ItemId>) {
    let mut at = 0;
    match class {
        1 => while let Some(id) = varuint(value, &mut at) { if id != 0 { out.push(ItemId(id)); } },
        3 if depth < 64 => while let Some(kind) = varuint(value, &mut at) {
            if kind == 0 { continue; }
            let (Some(_), Some(length)) = (varuint(value, &mut at), varuint(value, &mut at)) else { break };
            let Some(props) = value.get(at..at.saturating_add(length as usize)) else { break };
            at += props.len();
            collect_props_item_refs(props, depth + 1, out);
        },
        _ => {}
    }
}
fn collect_props_item_refs(data: &[u8], depth: u32, out: &mut Vec<ItemId>) {
    let mut at = 0;
    while let Some(tag) = varuint(data, &mut at) {
        let Some(length) = varuint(data, &mut at) else { break };
        let Some(value) = data.get(at..at.saturating_add(length as usize)) else { break };
        at += value.len();
        collect_item_refs(tag >> 2 & 3, value, depth, out);
    }
}
fn path_fallback_effect(old: &PathItem, new: &PathItem) -> FallbackEffect {
    if old.hidden && new.hidden { return FallbackEffect::Keep; }
    if old.hidden && !new.hidden { return FallbackEffect::Stale; }
    if !old.hidden && !new.hidden
        && old.geometry == new.geometry
        && old.style == new.style
        && old.fill_rule == new.fill_rule
        && old.clip == new.clip
        && old.unknown == new.unknown
    {
        return FallbackEffect::Keep;
    }
    FallbackEffect::Discard
}
fn splice_fallback_effect(old: Option<&Record>, replacement: &[Record]) -> FallbackEffect {
    let Some(Record::Path(old)) = old else { return FallbackEffect::Discard; };
    if replacement.is_empty() {
        return if old.hidden { FallbackEffect::Keep } else { FallbackEffect::Discard };
    }
    if let [Record::Path(new)] = replacement {
        return path_fallback_effect(old, new);
    }
    if old.hidden {
        if replacement.iter().all(|r| r.path().is_some_and(|p| p.hidden)) {
            return FallbackEffect::Keep;
        }
        if replacement.iter().all(|r| r.path().is_some()) {
            return FallbackEffect::Stale;
        }
    }
    FallbackEffect::Discard
}

#[derive(Debug)]
struct CachedTable<T>(Mutex<Option<Arc<T>>>);
impl<T> Default for CachedTable<T> {
    fn default() -> Self { Self(Mutex::new(None)) }
}
impl<T> CachedTable<T> {
    fn get(&self) -> Option<Arc<T>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }
    fn get_or_init(&self, build: impl FnOnce() -> T) -> Arc<T> {
        if let Some(table) = self.get() { return table; }
        let built = Arc::new(build());
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert(built).clone()
    }
    fn clear(&self) {
        *self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }
    #[cfg(any(test, feature = "test-support"))]
    fn is_loaded(&self) -> bool {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner).is_some()
    }
}

#[derive(Debug)]
struct Root {
    chunks: Box<[Resource<VectorChunk>]>,
    slots: Arc<[Slot]>,
    counter: u64,
    transform: Affine64,
    inverse: Affine64,
    fallback: Option<VectorFallback>,
    clear_image: Option<super::Image>,
    anchor_unknown: Unknown,
    anchor_resource: Option<Resource<[u8]>>,
    valid: OnceLock<Result<(), VectorValidateError>>,
    texts_resolved: OnceLock<()>,
    plan: CachedTable<DrawPlan>,
    tree: CachedTable<tree::TreeMap>,
    content: crate::raster::ContentName,
}
impl Default for Root {
    fn default() -> Self {
        Self {
            chunks: Box::default(),
            slots: Arc::default(),
            counter: 0,
            transform: Affine64::default(),
            inverse: Affine64::default(),
            fallback: None,
            clear_image: None,
            anchor_unknown: None,
            anchor_resource: None,
            valid: OnceLock::new(),
            texts_resolved: OnceLock::new(),
            plan: CachedTable::default(),
            tree: CachedTable::default(),
            content: crate::raster::ContentName::fresh(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct VectorObject { root: Arc<Root> }
type AnchorFields = (Option<VectorFallback>, Option<super::Image>, Unknown, Option<Resource<[u8]>>);
#[derive(Clone, Debug)]
pub struct WeakVectorObject(std::sync::Weak<Root>);
impl WeakVectorObject {
    pub fn alive(&self) -> bool { self.0.strong_count() > 0 }
    pub(crate) fn identity(&self) -> Option<usize> { self.alive().then_some(self.0.as_ptr() as usize) }
}
impl PartialEq for VectorObject {
    fn eq(&self, other: &Self) -> bool {
        self.same_root(other) || (self.transform() == other.transform() && self.fallback() == other.fallback()
            && self.anchor_unknown() == other.anchor_unknown()
            && self.chunks().len() == other.chunks().len() && self.slots() == other.slots() && self.next_item() == other.next_item()
            && self.chunks().iter().zip(other.chunks()).all(|(a, b)| a.same_owner(b) || **a == **b))
    }
}
impl VectorObject {
    pub fn content_version(&self) -> crate::raster::ContentVersion { self.root.content.into() }
    pub fn draw_plan(&self) -> Arc<DrawPlan> {
        self.root.plan.get_or_init(|| plan::build_draw_plan(self))
    }
    pub(crate) fn release_caches(&self) {
        self.root.plan.clear();
        self.root.tree.clear();
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn cached_tables(&self) -> (bool, bool) {
        (self.root.plan.is_loaded(), self.root.tree.is_loaded())
    }
    pub fn transform(&self) -> Affine64 { self.root.transform }
    pub fn inverse_transform(&self) -> Affine64 { self.root.inverse }
    pub fn fallback(&self) -> Option<&VectorFallback> { self.root.fallback.as_ref() }
    pub(crate) fn save_fallback_image(&self) -> Option<&super::Image> {
        self.root.fallback.as_ref().map(|fb| &fb.image).or(self.root.clear_image.as_ref())
    }
    pub fn anchor_unknown(&self) -> &Unknown { &self.root.anchor_unknown }
    pub fn anchor_resource(&self) -> Option<&Resource<[u8]>> { self.root.anchor_resource.as_ref() }
    pub fn uses_newer_required(&self) -> bool { object_uses_newer_required(self.chunks(), self.slots()) }
    pub fn needs_fallback(&self) -> bool { !self.root.transform.is_identity() || self.uses_newer_required() || self.root.anchor_unknown.is_some() }
    pub fn needs_fallback_capture(&self) -> bool {
        self.needs_fallback() && self.root.fallback.as_ref().is_none_or(|fb| fb.stale)
    }
    pub fn map_local(&self, p: [f64; 2]) -> [f64; 2] { self.root.transform.map(p) }
    pub fn unmap_layer(&self, p: [f64; 2]) -> [f64; 2] { self.root.inverse.map(p) }
    pub fn layer_to_local_delta(&self, layer_transform: Affine64) -> Affine64 {
        if self.root.transform.is_identity() { layer_transform } else { self.root.inverse.compose(layer_transform).compose(self.root.transform) }
    }
    pub fn into_local_paths(&self, paths: Vec<PathItem>) -> Result<Vec<PathItem>, &'static str> {
        if self.root.transform.is_identity() { return Ok(paths); }
        paths.into_iter().map(|path| path.transformed(self.root.inverse, true)).collect()
    }
    fn derived(&self, fresh_content: bool, edit: impl FnOnce(&mut Root)) -> Self {
        let mut root = Root {
            chunks: self.root.chunks.clone(),
            slots: self.root.slots.clone(),
            counter: self.next_item(),
            transform: self.root.transform,
            inverse: self.root.inverse,
            fallback: self.root.fallback.clone(),
            clear_image: self.root.clear_image.clone(),
            anchor_unknown: self.root.anchor_unknown.clone(),
            anchor_resource: self.root.anchor_resource.clone(),
            valid: OnceLock::new(),
            texts_resolved: OnceLock::new(),
            plan: CachedTable::default(),
            tree: CachedTable::default(),
            content: if fresh_content { crate::raster::ContentName::fresh() } else { self.root.content },
        };
        edit(&mut root);
        Self { root: Arc::new(root) }
    }
    pub(crate) fn same_fallback_image(&self, other: &Self) -> bool {
        match (self.save_fallback_image(), other.save_fallback_image()) {
            (None, None) => true,
            (Some(a), Some(b)) => a.id() == b.id() && Arc::ptr_eq(a.storage(), b.storage()),
            _ => false,
        }
    }
    fn resolve_anchor_fields(
        &self,
        transform: Affine64,
        uses_newer: bool,
        fallback: Option<VectorFallback>,
        anchor_unknown: Unknown,
        anchor_resource: Option<Resource<[u8]>>,
    ) -> AnchorFields {
        if !transform.is_identity() || uses_newer || anchor_unknown.is_some() {
            let clear_image = fallback.is_none().then(|| self.root.clear_image.clone().unwrap_or_else(clear_fallback_image));
            let effective_anchor = fallback.as_ref().map_or(Affine64::default(), |fb| fb.anchor);
            let anchor_resource = anchor_resource.unwrap_or_else(|| make_anchor_resource(effective_anchor, &anchor_unknown));
            (fallback, clear_image, anchor_unknown, Some(anchor_resource))
        } else {
            (None, None, None, None)
        }
    }
    fn with_transform_and_fallback(&self, transform: Affine64, fallback_affine: impl FnOnce(&VectorFallback) -> Affine64) -> Result<Self, &'static str> {
        let transform = transform.canonical();
        transform.validate().map_err(|_| "Invalid vector transform")?;
        let inverse = transform.inverse().ok_or("Singular vector transform")?;
        let fallback = self.root.fallback.as_ref().map(|fb| -> Result<VectorFallback, &'static str> {
            let affine = fallback_affine(fb).canonical();
            affine.validate().map_err(|_| "Invalid vector fallback affine")?;
            Ok(VectorFallback { affine, ..fb.clone() })
        }).transpose()?;
        let (fallback, clear_image, anchor_unknown, anchor_resource) = self.resolve_anchor_fields(
            transform, self.uses_newer_required(), fallback, self.root.anchor_unknown.clone(), self.root.anchor_resource.clone(),
        );
        Ok(self.derived(true, |root| {
            root.transform = transform;
            root.inverse = inverse;
            root.fallback = fallback;
            root.clear_image = clear_image;
            root.anchor_unknown = anchor_unknown;
            root.anchor_resource = anchor_resource;
        }))
    }
    pub fn with_transform(&self, transform: Affine64) -> Result<Self, &'static str> {
        let transform = transform.canonical();
        if transform == self.root.transform {
            transform.validate().map_err(|_| "Invalid vector transform")?;
            return Ok(self.clone());
        }
        self.with_transform_and_fallback(transform, |fb| transform.compose(fb.anchor))
    }
    pub fn compose_transform(&self, map: Affine64) -> Result<Self, &'static str> {
        self.with_transform_and_fallback(map.compose(self.root.transform), |fb| map.compose(fb.affine))
    }
    pub(crate) fn with_loaded_anchor(
        &self,
        transform: Affine64,
        fallback: Option<VectorFallback>,
        anchor_unknown: Unknown,
        anchor_resource: Option<Resource<[u8]>>,
    ) -> Result<Self, &'static str> {
        let transform = transform.canonical();
        transform.validate().map_err(|_| "Invalid vector transform")?;
        let inverse = transform.inverse().ok_or("Singular vector transform")?;
        if let Some(fb) = &fallback {
            fb.anchor.validate().map_err(|_| "Invalid vector anchor affine")?;
            fb.affine.validate().map_err(|_| "Invalid vector fallback affine")?;
        }
        let anchor_slots_ok = unknown_references(&anchor_unknown).1.is_none_or(|slot| slot < self.slots().len() as u64);
        let (fallback, clear_image, anchor_unknown, anchor_resource) =
            self.resolve_anchor_fields(transform, self.uses_newer_required(), fallback, anchor_unknown, anchor_resource);
        let next = self.derived(true, |root| {
            root.transform = transform;
            root.inverse = inverse;
            root.fallback = fallback;
            root.clear_image = clear_image;
            root.anchor_unknown = anchor_unknown;
            root.anchor_resource = anchor_resource;
        });
        if anchor_slots_ok && self.root.valid.get() == Some(&Ok(())) {
            let _ = next.root.valid.set(Ok(()));
        }
        Ok(next)
    }
    pub fn with_captured_fallback(&self, image: super::Image, anchor: Affine64) -> Result<Self, &'static str> {
        let anchor = anchor.canonical();
        anchor.validate().map_err(|_| "Invalid vector anchor affine")?;
        let affine = self.root.transform.compose(anchor).canonical();
        affine.validate().map_err(|_| "Invalid vector fallback affine")?;
        let prev_anchor = self.root.fallback.as_ref().map_or(Affine64::default(), |fb| fb.anchor);
        let anchor_changed = prev_anchor != anchor;
        let anchor_unknown = if anchor_changed { retained(&self.root.anchor_unknown, true) } else { self.root.anchor_unknown.clone() };
        let needs = !self.root.transform.is_identity() || self.uses_newer_required() || anchor_unknown.is_some();
        let (fallback, anchor_unknown, anchor_resource) = if needs {
            let anchor_resource = if !anchor_changed && anchor_unknown == self.root.anchor_unknown {
                self.root.anchor_resource.clone()
            } else {
                None
            }.unwrap_or_else(|| make_anchor_resource(anchor, &anchor_unknown));
            (Some(VectorFallback { image, affine, anchor, stale: false }), anchor_unknown, Some(anchor_resource))
        } else { (None, None, None) };
        Ok(self.derived(false, |root| {
            root.fallback = fallback;
            root.clear_image = None;
            root.anchor_unknown = anchor_unknown;
            root.anchor_resource = anchor_resource;
        }))
    }
    pub(crate) fn with_remapped_resources(
        &self,
        chunks: Option<Vec<Resource<VectorChunk>>>,
        anchor: Option<Resource<[u8]>>,
        slots: Option<Arc<[Slot]>>,
        fallback_image: Option<super::Image>,
    ) -> Self {
        let next = self.derived(false, |root| {
            if let Some(chunks) = chunks { root.chunks = chunks.into(); }
            if let Some(anchor) = anchor { root.anchor_resource = Some(anchor); }
            if let Some(slots) = slots { root.slots = slots; }
            if let Some(image) = fallback_image {
                if let Some(fb) = &mut root.fallback {
                    fb.image = image;
                } else if root.clear_image.is_some() {
                    root.clear_image = Some(image);
                }
            }
        });
        if let Some(valid) = self.root.valid.get().copied() { let _ = next.root.valid.set(valid); }
        next
    }
    pub fn resolve_texts(&self) -> Result<Self, &'static str> {
        self.resolve_texts_with_frames(Vec::new())
    }
    pub(crate) fn resolve_texts_with_frames(&self, pre_frames: Vec<crate::package::text_frame::PreFrame>) -> Result<Self, &'static str> {
        if self.root.texts_resolved.get().is_some() || !self.chunks().iter().any(|c| c.summary().newer_required && c.records().iter().any(|r| matches!(r, Record::Text(_)))) {
            return Ok(self.clone());
        }
        let mut chunks = self.chunks().to_vec();
        let mut slots = self.slots().to_vec();
        let changed = crate::package::text_frame::resolve_vector_texts_with_reader(
            &mut chunks, &mut slots, None, pre_frames,
        ).map_err(|_| "Vector text cannot be resolved")?;
        let resolved = if changed { self.with_remapped_resources(Some(chunks), None, Some(slots.into()), None) } else { self.clone() };
        let _ = resolved.root.texts_resolved.set(());
        Ok(resolved)
    }
    pub fn cleared(&self) -> Self {
        if !self.needs_fallback() && self.slots().is_empty() { return Self::default(); }
        self.rechunked(Vec::new(), FallbackEffect::Discard)
    }
    pub fn from_chunks(chunks: Vec<Resource<VectorChunk>>) -> Self { Self::with_slots(chunks, Arc::default()) }
    pub fn with_slots(chunks: Vec<Resource<VectorChunk>>, slots: Arc<[Slot]>) -> Self {
        let needs = object_uses_newer_required(&chunks, &slots);
        let anchor_resource = needs.then(|| make_anchor_resource(Affine64::default(), &None));
        let clear_image = needs.then(clear_fallback_image);
        Self { root: Arc::new(Root { chunks: chunks.into(), slots, clear_image, anchor_resource, ..Root::default() }) }
    }
    fn rechunked(&self, chunks: Vec<Resource<VectorChunk>>, effect: FallbackEffect) -> Self {
        let prev_anchor = self.root.fallback.as_ref().map_or(Affine64::default(), |fb| fb.anchor);
        let anchor_changed = effect == FallbackEffect::Discard && !prev_anchor.is_identity();
        let anchor_unknown = if anchor_changed { retained(&self.root.anchor_unknown, true) } else { self.root.anchor_unknown.clone() };
        let fallback = match effect {
            FallbackEffect::Keep => self.root.fallback.clone(),
            FallbackEffect::Stale => self.root.fallback.as_ref().map(|fb| VectorFallback { stale: true, ..fb.clone() }),
            FallbackEffect::Discard => None,
        };
        let effective_anchor = fallback.as_ref().map_or(Affine64::default(), |fb| fb.anchor);
        let kept_resource = (effective_anchor == prev_anchor && anchor_unknown == self.root.anchor_unknown)
            .then(|| self.root.anchor_resource.clone())
            .flatten();
        let (fallback, clear_image, anchor_unknown, anchor_resource) = self.resolve_anchor_fields(
            self.root.transform, object_uses_newer_required(&chunks, self.slots()), fallback, anchor_unknown, kept_resource,
        );
        self.derived(true, |root| {
            root.chunks = chunks.into();
            root.fallback = fallback;
            root.clear_image = clear_image;
            root.anchor_unknown = anchor_unknown;
            root.anchor_resource = anchor_resource;
        })
    }
    pub fn with_next_item(&self, next_item: u64) -> Self {
        self.derived(false, |root| { root.counter = next_item; })
    }
    pub fn next_item(&self) -> u64 { self.chunks().iter().map(|chunk| chunk.summary().next_item).fold(self.root.counter.max(1), u64::max) }
    pub fn slots(&self) -> &Arc<[Slot]> { &self.root.slots }
    pub fn shares_slots(&self, other: &Self) -> bool { !self.slots().is_empty() && Arc::ptr_eq(self.slots(), other.slots()) }
    pub fn from_records(records: Vec<Record>) -> Self { Self::from_chunks(pack(records)) }
    pub fn chunks(&self) -> &[Resource<VectorChunk>] { &self.root.chunks }
    pub fn chunks_reaching(&self, rect: [f64; 4]) -> impl Iterator<Item = &Resource<VectorChunk>> {
        let local = self.root.inverse.map_bounds(rect);
        self.chunks().iter().filter(move |chunk| chunk.summary().bounds.is_some_and(|bounds| overlaps(bounds, local)))
    }
    pub fn same_root(&self, other: &Self) -> bool { Arc::ptr_eq(&self.root, &other.root) }
    pub fn identity(&self) -> usize { Arc::as_ptr(&self.root) as usize }
    pub fn weak(&self) -> WeakVectorObject { WeakVectorObject(Arc::downgrade(&self.root)) }
    pub(crate) fn downgrade(&self) -> WeakVectorObject { self.weak() }
    pub fn records(&self) -> impl DoubleEndedIterator<Item = (Position, &Record)> {
        self.chunks().iter().enumerate().flat_map(|(c, chunk)| chunk.records().iter().enumerate()
            .map(move |(i, record)| (Position { chunk: c as u32, index: i as u32 }, record)))
    }
    pub fn paths(&self) -> impl DoubleEndedIterator<Item = (Position, &PathItem)> {
        self.records().filter_map(|(p, r)| r.path().map(|path| (p, path)))
    }
    pub fn record(&self, position: Position) -> Option<&Record> {
        self.chunks().get(position.chunk as usize)?.records().get(position.index as usize)
    }
    pub fn record_count(&self) -> usize { self.chunks().iter().map(|c| c.records().len()).sum() }
    pub fn path_count(&self) -> usize { self.chunks().iter().map(|c| c.summary().paths as usize).sum() }
    pub fn anchor_count(&self) -> u64 { self.chunks().iter().map(|c| c.summary().anchors).sum() }
    pub fn local_bounds(&self) -> Option<[f64; 4]> {
        if self.has_tree_or_text() { return self.draw_plan().bounds; }
        self.chunks().iter().filter_map(|c| c.summary().bounds).fold(None, |a, b| Some(union(a, b)))
    }
    pub fn bounds(&self) -> Option<[f64; 4]> {
        self.local_bounds().map(|b| self.root.transform.map_bounds(b))
    }
    fn validate_slots(&self) -> Result<(), &'static str> {
        let limit = self.slots().len() as u64;
        if unknown_references(&self.root.anchor_unknown).1.is_some_and(|slot| slot >= limit) {
            return Err("Slot index exceeds the object's slots");
        }
        if self.chunks().iter().any(|chunk| chunk.summary().max_slot.is_some_and(|slot| slot >= limit)) {
            return Err("Slot index exceeds the object's slots");
        }
        Ok(())
    }
    fn validate_limits(&self) -> Result<(), &'static str> {
        if self.record_count() > crate::package::vector_records::MAX_RECORDS {
            return Err("Vector object exceeds record admission");
        }
        if self.chunks().iter().any(|c| {
            c.records().is_empty()
                || c.records().len() > CHUNK_RECORDS
                || !c.fits_wire_limit(crate::package::vector_records::MAX_CHUNK_BYTES)
        }) {
            return Err("Vector chunk exceeds admission");
        }
        Ok(())
    }
    fn validate_text_links_with(&self, mut has: impl FnMut(ItemId) -> bool) -> Result<(), &'static str> {
        if !self.chunks().iter().any(|c| c.summary().has_text_links) { return Ok(()); }
        for chunk in self.chunks() {
            if !chunk.summary().has_text_links { continue; }
            for record in chunk.records() {
                if let Record::Text(text) = record
                    && text.links.iter().any(|&id| !has(id))
                {
                    return Err("Text V22 link names an absent item");
                }
            }
        }
        Ok(())
    }
    fn validate_protected_against(&self, previous: &Self) -> Result<(), &'static str> {
        if !previous.chunks().iter().any(|c| c.summary().has_protected) { return Ok(()); }
        for chunk in previous.chunks() {
            if !chunk.summary().has_protected { continue; }
            for record in chunk.records() {
                match record {
                    Record::Text(prev_t) if prev_t.state.is_settled() => {
                        let Some(new_pos) = self.find(prev_t.id) else { continue; };
                        let Some(new_t) = self.record(new_pos).and_then(Record::text) else {
                            return Err("Cannot replace a settled text item");
                        };
                        if new_t.story_slot != prev_t.story_slot
                            || new_t.result_slot != prev_t.result_slot
                            || new_t.frame_bytes != prev_t.frame_bytes
                            || new_t.media != prev_t.media
                            || new_t.links != prev_t.links
                        {
                            return Err("Cannot change settled text bindings");
                        }
                        for slot_idx in [prev_t.story_slot, prev_t.result_slot].into_iter().chain(prev_t.media.iter().copied()) {
                            if !same_frozen_slot(self.slots().get(slot_idx), previous.slots().get(slot_idx)) {
                                return Err("Cannot change a slot named by a settled text");
                            }
                        }
                        for &target in prev_t.links.iter() {
                            let Some(new_target_pos) = self.find(target) else {
                                return Err("Cannot remove an item linked by a settled text");
                            };
                            if let Some(old_p) = previous.path_item(target) {
                                if let Some(old_b) = old_p.balloon.as_ref() {
                                    let Some(new_b) = self.record(new_target_pos).and_then(Record::path).and_then(|p| p.balloon.as_ref()) else {
                                        return Err("Cannot drop a balloon recipe linked by a settled text");
                                    };
                                    if !old_b.bodies.iter().all(|b| new_b.body(b.key).is_some()) {
                                        return Err("Cannot remove a balloon body key linked by a settled text");
                                    }
                                }
                                if let Some(old_raw) = raw_balloon_v14(old_p)
                                    && self.record(new_target_pos).and_then(Record::path).and_then(raw_balloon_v14) != Some(old_raw)
                                {
                                    return Err("Cannot drop a balloon recipe linked by a settled text");
                                }
                            }
                        }
                    }
                    Record::Opaque(o) => {
                        let mut refs = Vec::new();
                        collect_props_item_refs(&o.properties, 0, &mut refs);
                        if refs.is_empty() || (o.id != 0 && !self.contains(ItemId(o.id))) { continue; }
                        for target in refs {
                            if let Some(prev_pos) = previous.find(target) {
                                let Some(new_pos) = self.find(target) else {
                                    return Err("Cannot remove an item referenced by an opaque record");
                                };
                                if previous.record(prev_pos) != self.record(new_pos) {
                                    return Err("Cannot modify an item referenced by an opaque record");
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<(), &'static str> {
        self.validate_typed().map_err(VectorValidateError::message)
    }
    pub(crate) fn validate_typed(&self) -> Result<(), VectorValidateError> {
        *self.root.valid.get_or_init(|| {
            self.root.transform.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector transform"))?;
            if let Some(fb) = &self.root.fallback {
                fb.anchor.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector anchor affine"))?;
                fb.affine.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector fallback affine"))?;
            }
            self.validate_slots().map_err(VectorValidateError::Invalid)?;
            self.validate_limits().map_err(VectorValidateError::Invalid)?;
            self.validate_nesting()?;
            let mut ids = IdSet::with_capacity_and_hasher(self.record_count(), IdBuild::default());
            for chunk in self.chunks() {
                chunk.local.map_err(VectorValidateError::Invalid)?;
                if !chunk.properties_fit() { return Err(VectorValidateError::Invalid("Vector property exceeds admission")); }
                if !chunk.ids.iter().all(|(id, _)| ids.insert(*id)) { return Err(VectorValidateError::Invalid(DUPLICATE)); }
            }
            self.validate_text_links_with(|id| ids.contains(&id)).map_err(VectorValidateError::Invalid)
        })
    }
    pub fn validate_changed(&self, previous: &Self) -> Result<(), &'static str> {
        self.validate_changed_with(previous, true).map_err(VectorValidateError::message)
    }
    pub(crate) fn validate_changed_with(&self, previous: &Self, protect: bool) -> Result<(), VectorValidateError> {
        if protect { self.validate_protected_against(previous).map_err(VectorValidateError::Invalid)?; }
        if previous.root.valid.get() != Some(&Ok(())) { return self.validate_typed(); }
        *self.root.valid.get_or_init(|| self.validate_edit_of(previous))
    }
    fn validate_nesting(&self) -> Result<(), VectorValidateError> {
        let limit = i64::from(super::text::MAX_TEXT_DEPTH);
        let (anchor_depth, anchor_over) = unknown_wire_depth(&self.root.anchor_unknown, 0);
        if anchor_over || i64::from(anchor_depth) > limit {
            return Err(VectorValidateError::NestingLimit);
        }
        let mut has_group = false;
        let mut has_opaque_parent = false;
        let mut uses_new_vocab = false;
        for chunk in self.chunks() {
            has_group |= chunk.nesting.has_group;
            has_opaque_parent |= chunk.nesting.has_opaque_parent;
            uses_new_vocab |= chunk.summary().newer_required;
        }
        let mut open = 0i64;
        for chunk in self.chunks() {
            let n = chunk.nesting;
            if open + n.low < 0 { return Err(VectorValidateError::Invalid(UNBALANCED)); }
            if n.local_over_64 || open + n.high > limit || (uses_new_vocab && open + n.peak > limit) {
                return Err(VectorValidateError::NestingLimit);
            }
            if !has_group && n.deepest_known.is_some_and(|depth| open + depth > 0) {
                return Err(VectorValidateError::Invalid(CONTAINED));
            }
            open += n.net;
        }
        if open != 0 { return Err(VectorValidateError::Invalid(UNBALANCED)); }
        if has_group && has_opaque_parent {
            let mut opaque_depth = 0u32;
            let mut stack = Vec::<bool>::new();
            for (_, record) in self.records() {
                match record {
                    Record::Path(_) | Record::Text(_) => if opaque_depth > 0 { return Err(VectorValidateError::Invalid(CONTAINED)); },
                    Record::Group(_) => {
                        if opaque_depth > 0 { return Err(VectorValidateError::Invalid(CONTAINED)); }
                        stack.push(true);
                    }
                    Record::Opaque(o) if o.kind & PARENT != 0 => { stack.push(false); opaque_depth += 1; }
                    Record::Opaque(_) => {}
                    Record::End => {
                        let Some(is_group) = stack.pop() else { return Err(VectorValidateError::Invalid(UNBALANCED)); };
                        if !is_group { opaque_depth -= 1; }
                    }
                }
            }
        }
        Ok(())
    }
    fn validate_edit_of(&self, previous: &Self) -> Result<(), VectorValidateError> {
        self.root.transform.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector transform"))?;
        if let Some(fb) = &self.root.fallback {
            fb.anchor.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector anchor affine"))?;
            fb.affine.validate().map_err(|_| VectorValidateError::Invalid("Invalid vector fallback affine"))?;
        }
        self.validate_slots().map_err(VectorValidateError::Invalid)?;
        self.validate_limits().map_err(VectorValidateError::Invalid)?;
        self.validate_nesting()?;
        let key = |chunk: &Resource<VectorChunk>| Arc::as_ptr(chunk.storage()) as usize;
        let before: HashSet<usize> = previous.chunks().iter().map(key).collect();
        let mut present = HashSet::with_capacity(self.chunks().len());
        let (mut kept, mut added) = (Vec::new(), Vec::new());
        for chunk in self.chunks() {
            if present.insert(key(chunk)) && before.contains(&key(chunk)) { kept.push(chunk); } else { added.push(chunk); }
        }
        let mut removed: Vec<ItemId> = previous.chunks().iter().filter(|chunk| !present.contains(&key(chunk)))
            .flat_map(|chunk| chunk.ids.iter().map(|(id, _)| *id)).collect();
        removed.sort_unstable();
        let mut fresh = Vec::new();
        for chunk in added {
            chunk.local.map_err(VectorValidateError::Invalid)?;
            if !chunk.properties_fit() { return Err(VectorValidateError::Invalid("Vector property exceeds admission")); }
            fresh.extend(chunk.ids.iter().map(|(id, _)| *id));
        }
        fresh.sort_unstable();
        if fresh.windows(2).any(|pair| pair[0] == pair[1]) { return Err(VectorValidateError::Invalid(DUPLICATE)); }
        let unseen: Vec<ItemId> = fresh.into_iter().filter(|id| removed.binary_search(id).is_err()).collect();
        let kept_ids: usize = kept.iter().map(|chunk| chunk.ids.len()).sum();
        let collides = if unseen.len().saturating_mul(kept.len()) <= kept_ids {
            unseen.iter().any(|&id| kept.iter().any(|chunk| chunk.contains(id)))
        } else {
            kept.iter().any(|chunk| chunk.ids.iter().any(|(id, _)| unseen.binary_search(id).is_ok()))
        };
        if collides { return Err(VectorValidateError::Invalid(DUPLICATE)); }
        self.validate_text_links_with(|id| self.contains(id)).map_err(VectorValidateError::Invalid)
    }
    pub(crate) fn tree_map(&self) -> Arc<tree::TreeMap> {
        self.root.tree.get_or_init(|| tree::TreeMap::build(self))
    }
    pub(crate) fn records_range(&self, start: Position, end: Position) -> impl Iterator<Item = (Position, &Record)> {
        let chunks = self.chunks();
        let (first, last) = ((start.chunk as usize).min(chunks.len()), (end.chunk as usize).min(chunks.len().saturating_sub(1)));
        chunks.get(first..=last).into_iter().flatten().enumerate().flat_map(move |(off, c)| {
            let (ci, recs) = (first + off, c.records());
            let from = if ci == start.chunk as usize { start.index as usize } else { 0 };
            let to = if ci == end.chunk as usize { (end.index as usize + 1).min(recs.len()) } else { recs.len() };
            recs.get(from..to).into_iter().flatten().enumerate().map(move |(i, r)| (Position { chunk: ci as u32, index: (from + i) as u32 }, r))
        })
    }
    pub fn contains(&self, id: ItemId) -> bool { self.chunks().iter().any(|chunk| chunk.contains(id)) }
    pub fn find(&self, id: ItemId) -> Option<Position> {
        if let Some(tree) = self.root.tree.get() { return tree.nodes.get(&id).map(|n| n.start); }
        self.chunks().iter().enumerate().find_map(|(chunk, records)| Some(Position { chunk: chunk as u32, index: records.index_of(id)? as u32 }))
    }
    fn located(&self, ids: &BTreeSet<ItemId>) -> Vec<Position> {
        if let Some(tree) = self.root.tree.get() {
            return ids.iter().filter_map(|id| tree.nodes.get(id).map(|n| n.start)).collect();
        }
        if ids.len().saturating_mul(self.chunks().len()) <= self.record_count() {
            ids.iter().filter_map(|&id| self.find(id)).collect()
        } else {
            let ids: IdSet = ids.iter().copied().collect();
            self.chunks().iter().enumerate().flat_map(|(chunk, records)| records.ids.iter().filter(|(id, _)| ids.contains(id))
                .map(move |&(_, index)| Position { chunk: chunk as u32, index })).collect()
        }
    }
    pub fn positions(&self, ids: &BTreeSet<ItemId>) -> BTreeMap<usize, Vec<usize>> {
        let mut found: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for position in self.located(ids) { found.entry(position.chunk as usize).or_default().push(position.index as usize); }
        found
    }
    fn ordered(&self, ids: &BTreeSet<ItemId>) -> Vec<Position> {
        let mut positions = self.located(ids);
        positions.sort_unstable();
        positions
    }
    pub fn selected_paths(&self, ids: &BTreeSet<ItemId>) -> Vec<(Position, &PathItem)> {
        self.ordered(ids).into_iter().filter_map(|position| Some((position, self.record(position)?.path()?))).collect()
    }
    pub fn transformed(&self, affine: Affine64) -> Result<Self, &'static str> {
        if self.has_tree_or_text() {
            return self.compose_transform(affine);
        }
        let mut edits = BTreeMap::new();
        for (chunk, records) in self.chunks().iter().enumerate().filter(|(_, chunk)| chunk.summary().paths > 0) {
            let records = records.records().iter().map(|record| match record {
                Record::Path(path) => path.transformed(affine, true).map(Record::Path),
                other => Ok(other.clone()),
            }).collect::<Result<Vec<_>, _>>()?;
            edits.insert(chunk, records);
        }
        Ok(self.edit_chunks(edits))
    }
    pub fn transform_items(&self, ids: &BTreeSet<ItemId>, affine: Affine64, scale_widths: bool) -> Result<Self, &'static str> {
        if self.has_tree_or_text() {
            crate::package::text_frame::valid_affine(affine).ok_or("Invalid transform")?;
        }
        self.transform_each_item(ids.iter().copied().map(|id| (id, affine)), scale_widths)
    }
    pub fn transform_each_item(&self, moves: impl IntoIterator<Item = (ItemId, Affine64)>, scale_widths: bool) -> Result<Self, &'static str> {
        if self.has_tree_or_text() {
            return self.transform_each_tree_item(moves, scale_widths);
        }
        let mut by_id: HashMap<ItemId, Affine64, IdBuild> = HashMap::with_hasher(IdBuild::default());
        for (id, affine) in moves {
            by_id.insert(id, affine);
        }
        if by_id.is_empty() { return Ok(self.clone()); }
        let ids: BTreeSet<ItemId> = by_id.keys().copied().collect();
        let paths = self.selected_paths(&ids).into_iter()
            .filter_map(|(position, path)| {
                let affine = by_id[&path.id];
                (!affine.is_identity()).then(|| path.transformed(affine, scale_widths).map(|path| (position, path)))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.with_paths(paths)
    }
    pub fn transform_paths(&self, positions: &[Position], affine: Affine64, scale_widths: bool) -> Result<Self, &'static str> {
        let paths = positions.iter().filter_map(|&position| Some((position, self.record(position)?.path()?)))
            .map(|(position, path)| path.transformed(affine, scale_widths).map(|path| (position, path))).collect::<Result<Vec<_>, _>>()?;
        self.with_paths(paths)
    }
    pub fn replace_paths(&self, paths: &[PathItem]) -> Result<Self, &'static str> {
        let placed: Vec<_> = paths.iter().map(|path| self.find(path.id).map(|at| (at, path.clone())).ok_or(REPLACED)).collect::<Result<_, _>>()?;
        self.with_paths(placed)
    }
    pub fn with_paths(&self, paths: impl IntoIterator<Item = (Position, PathItem)>) -> Result<Self, &'static str> {
        let mut grouped: BTreeMap<usize, Vec<(usize, PathItem)>> = BTreeMap::new();
        for (position, path) in paths {
            grouped.entry(position.chunk as usize).or_default().push((position.index as usize, path));
        }
        if grouped.is_empty() { return Ok(self.clone()); }
        if grouped.keys().next_back().is_some_and(|last| *last >= self.chunks().len()) { return Err(REPLACED); }
        let mut valid = self.root.valid.get().copied().filter(Result::is_ok)
            .filter(|_| !self.chunks().iter().any(|c| c.nesting.has_group || c.summary().newer_required));
        let mut effect = if self.root.fallback.is_some() { FallbackEffect::Keep } else { FallbackEffect::Discard };
        if effect != FallbackEffect::Discard {
            'fallback: for (&c, edits) in &grouped {
                let records = self.chunks()[c].records();
                for (i, path) in edits {
                    let old = records.get(*i).and_then(Record::path).filter(|old| old.id == path.id).ok_or(REPLACED)?;
                    effect = effect.combine(path_fallback_effect(old, path));
                    if effect == FallbackEffect::Discard { break 'fallback; }
                }
            }
        }
        let slot_limit = self.slots().len() as u64;
        let mut chunks: Vec<Resource<VectorChunk>> = Vec::with_capacity(self.chunks().len());
        for (index, chunk) in self.chunks().iter().enumerate() {
            let Some(paths) = grouped.remove(&index) else { chunks.push(chunk.clone()); continue };
            let edited = chunk.with_paths(paths)?;
            if edited.local.is_err()
                || edited.summary().newer_required
                || edited.nesting.local_over_64
                || edited.summary().max_slot.is_some_and(|slot| slot >= slot_limit)
                || !edited.fits_wire_limit(crate::package::vector_records::MAX_CHUNK_BYTES)
                || !edited.properties_fit()
            {
                valid = None;
            }
            push_packed(&mut chunks, edited);
        }
        let object = self.rechunked(chunks, effect);
        if let Some(valid) = valid { let _ = object.root.valid.set(valid); }
        Ok(object)
    }
    pub fn selected(&self, ids: &BTreeSet<ItemId>) -> Vec<PathItem> {
        self.selected_paths(ids).into_iter().map(|(_, path)| path.clone()).collect()
    }
    pub fn copies(&self, ids: &BTreeSet<ItemId>, target: &VectorObject) -> Result<(BTreeSet<ItemId>, Vec<Record>), &'static str> {
        let bake = (!self.same_root(target) && self.transform() != target.transform())
            .then(|| target.inverse_transform().compose(self.transform()));
        self.copy_paths_into(self.selected(ids), target, bake)
    }
    pub(crate) fn copy_paths_into(
        &self,
        paths: Vec<PathItem>,
        target: &VectorObject,
        affine: Option<Affine64>,
    ) -> Result<(BTreeSet<ItemId>, Vec<Record>), &'static str> {
        if u64::MAX - target.next_item() < paths.len() as u64 {
            return Err("No vector item identities remain");
        }
        let mut fresh = BTreeSet::new();
        let mut records = Vec::with_capacity(paths.len());
        for (path, id) in paths.into_iter().zip(target.allocate_ids()) {
            fresh.insert(id);
            let path = if self.same_root(target) { path } else { path.detached(!self.shares_slots(target)) };
            let path = match affine {
                Some(affine) => path.transformed(affine, true)?,
                None => path,
            };
            records.push(Record::Path(PathItem { id, unknown: retained(&path.unknown, true), ..path }));
        }
        Ok((fresh, records))
    }
    pub fn present(&self, ids: &BTreeSet<ItemId>) -> BTreeSet<ItemId> {
        self.located(ids).into_iter().filter_map(|position| self.record(position)?.id()).collect()
    }
    pub fn items_edited_in_place(&self, edited: &Self) -> Option<BTreeSet<ItemId>> {
        if self.transform() != edited.transform() || self.chunks().len() != edited.chunks().len() { return None; }
        let mut items = BTreeSet::new();
        for (before, after) in self.chunks().iter().zip(edited.chunks()).filter(|(before, after)| !before.same_owner(after)) {
            let (before, after) = (before.records(), after.records());
            if !before.iter().map(Record::id).eq(after.iter().map(Record::id)) { return None; }
            items.extend(before.iter().zip(after).filter(|(before, after)| !before.draws_like(after)).filter_map(|(_, after)| after.id()));
        }
        if items.is_empty() { return Some(items); }
        let plans = [self.draw_plan(), edited.draw_plan()];
        items.iter().all(|id| {
            let [before, after] = plans.each_ref().map(|plan| plan.item(*id).is_some_and(|item| !item.hidden && !item.op_range.is_empty()));
            before == after
        }).then_some(items)
    }
    pub fn items_bounds(&self, ids: &BTreeSet<ItemId>) -> Option<[f64; 4]> {
        if self.has_tree_or_text() {
            let tree = self.tree_map();
            return self.topmost_items(ids).into_iter().filter_map(|id| self.item_bounds_in(&tree, id)).fold(None, |a, b| Some(union(a, b)));
        }
        let w = self.root.transform;
        self.located(ids).into_iter()
            .filter_map(|position| self.record(position)?.path().map(|path| w.map_bounds(path.bounds())))
            .fold(None, |a, b| Some(union(a, b)))
    }
    pub fn allocate_ids(&self) -> impl Iterator<Item = ItemId> + use<> { (self.next_item()..u64::MAX).map(ItemId) }
    pub fn allocate_id(&self) -> ItemId { ItemId(self.next_item()) }
    pub fn insert_front(&self, records: Vec<Record>) -> Self { self.insert(records, true) }
    pub fn insert_back(&self, records: Vec<Record>) -> Self { self.insert(records, false) }
    fn insert(&self, records: Vec<Record>, front: bool) -> Self {
        if records.is_empty() { return self.clone(); }
        let effect = if records.iter().all(|record| record.path().is_some_and(|path| path.hidden)) {
            FallbackEffect::Keep
        } else {
            FallbackEffect::Stale
        };
        if self.chunks().is_empty() { return self.rechunked(pack(records), effect); }
        let at = if front { 0 } else { self.chunks().len() - 1 };
        let edge_chunk = &self.chunks()[at];
        if edge_chunk.records().len() + records.len() <= CHUNK_RECORDS {
            let added_bound = records.iter().map(record_wire_bound).fold(0usize, usize::saturating_add);
            if edge_chunk.wire_bound.saturating_add(added_bound) <= crate::package::vector_records::MAX_CHUNK_BYTES {
                let edge = edge_chunk.records();
                let joined = if front { records.into_iter().chain(edge.iter().cloned()).collect() } else { edge.iter().cloned().chain(records).collect() };
                return self.edit_chunks_preserving(BTreeMap::from([(at, joined)]), effect);
            }
        }
        let mut chunks = self.chunks().to_vec();
        if front { chunks.splice(0..0, pack(records)); } else { chunks.extend(pack(records)); }
        self.rechunked(chunks, effect)
    }
    fn step(&self, position: Position, forward: bool) -> Option<Position> {
        let (chunk, index) = (position.chunk as usize, position.index as usize);
        if forward {
            if index > 0 { return Some(Position { chunk: position.chunk, index: position.index - 1 }); }
            (0..chunk).rev().find(|c| !self.chunks()[*c].records().is_empty()).map(|c| Position { chunk: c as u32, index: self.chunks()[c].records().len() as u32 - 1 })
        } else {
            if index + 1 < self.chunks()[chunk].records().len() { return Some(Position { chunk: position.chunk, index: position.index + 1 }); }
            (chunk + 1..self.chunks().len()).find(|c| !self.chunks()[*c].records().is_empty()).map(|c| Position { chunk: c as u32, index: 0 })
        }
    }
    pub fn arrange(&self, ids: &BTreeSet<ItemId>, arrange: Arrange) -> Self {
        if self.has_tree_or_text() { return self.arrange_tree_items(ids, arrange); }
        let selected = self.ordered(ids);
        let record = |p: Position| self.record(p).cloned().unwrap();
        let forward = matches!(arrange, Arrange::Front | Arrange::Forward);
        if matches!(arrange, Arrange::Front | Arrange::Back) {
            let edge = if forward { self.records().next() } else { self.records().next_back() }.map(|(p, _)| p);
            let mut packed = edge;
            let ordered: Vec<Position> = if forward { selected.clone() } else { selected.iter().rev().copied().collect() };
            if ordered.iter().all(|p| { let at = packed == Some(*p); packed = packed.and_then(|q| self.step(q, !forward)); at }) { return self.clone(); }
            let moved = selected.iter().map(|p| record(*p)).collect();
            let removed = self.replace(selected.iter().map(|p| (*p, None)));
            return if forward { removed.insert_front(moved) } else { removed.insert_back(moved) };
        }
        let ordered: Vec<Position> = if forward { selected } else { selected.into_iter().rev().collect() };
        let mut changes = BTreeMap::new();
        let mut run: Vec<Position> = Vec::new();
        for (i, &p) in ordered.iter().enumerate() {
            run.push(p);
            if ordered.get(i + 1).is_some_and(|next| self.step(p, !forward) == Some(*next)) { continue; }
            let block = std::mem::take(&mut run);
            let Some(jumped) = self.step(block[0], forward).filter(|q| self.record(*q).is_some_and(|r| r.path().is_some())) else { continue };
            let slots: Vec<Position> = std::iter::once(jumped).chain(block.iter().copied()).collect();
            let records = block.iter().map(|q| record(*q)).chain([record(jumped)]);
            changes.extend(slots.into_iter().zip(records));
        }
        if changes.is_empty() { return self.clone(); }
        self.replace(changes.into_iter().map(|(p, r)| (p, Some(r))))
    }
    pub fn replace(&self, changes: impl IntoIterator<Item = (Position, Option<Record>)>) -> Self {
        self.splice(changes.into_iter().map(|(position, record)| (position, record.into_iter().collect())).collect())
    }
    pub fn splice(&self, changes: BTreeMap<Position, Vec<Record>>) -> Self {
        if changes.is_empty() { return self.clone(); }
        let mut effect = FallbackEffect::Keep;
        let mut grouped: BTreeMap<u32, Vec<(u32, Vec<Record>)>> = BTreeMap::new();
        for (position, records) in changes {
            effect = effect.combine(splice_fallback_effect(self.record(position), &records));
            grouped.entry(position.chunk).or_default().push((position.index, records));
        }
        let edits = grouped.into_iter().map(|(chunk, changes)| {
            let mut records: Vec<Vec<Record>> = self.chunks()[chunk as usize].records().iter().cloned().map(|record| vec![record]).collect();
            for (index, replacement) in changes { records[index as usize] = replacement; }
            (chunk as usize, records.into_iter().flatten().collect())
        }).collect();
        self.edit_chunks_preserving(edits, effect)
    }
    pub fn edit_chunks(&self, edits: BTreeMap<usize, Vec<Record>>) -> Self {
        self.edit_chunks_preserving(edits, FallbackEffect::Discard)
    }
    fn edit_chunks_preserving(&self, mut edits: BTreeMap<usize, Vec<Record>>, effect: FallbackEffect) -> Self {
        let mut chunks: Vec<Resource<VectorChunk>> = Vec::with_capacity(self.chunks().len() + edits.len());
        for (index, chunk) in self.chunks().iter().enumerate() {
            let Some(records) = edits.remove(&index) else { chunks.push(chunk.clone()); continue };
            for packed in pack(records) { push_packed_res(&mut chunks, packed); }
        }
        self.rechunked(chunks, effect)
    }
}
pub(crate) fn record_wire_bound(record: &Record) -> usize {
    fn unk(u: &Unknown) -> usize {
        u.iter().flat_map(|u| u.iter()).fold(0usize, |a, p| a.saturating_add(p.value.len().saturating_add(20)))
    }
    fn geo(g: &PathGeometry) -> usize {
        16usize.saturating_add(g.subpaths().len().saturating_mul(16)).saturating_add(g.anchor_count().saturating_mul(64))
    }
    fn paint(p: &Paint) -> usize {
        match p {
            Paint::Color { unknown, .. } => 80usize.saturating_add(unk(unknown)),
            Paint::Gradient { gradient, unknown } => 180usize.saturating_add(gradient.stops.len().saturating_mul(32)).saturating_add(unk(unknown)),
            Paint::Opaque(o) => 32usize.saturating_add(o.properties.len()),
        }
    }
    fn entry(e: &PaintEntry) -> usize {
        match e {
            PaintEntry::Fill(f) => 64usize.saturating_add(paint(&f.paint)).saturating_add(unk(&f.unknown)),
            PaintEntry::Stroke(s) => 192usize.saturating_add(paint(&s.paint))
                .saturating_add(s.profile.as_ref().map_or(0, |p| 16usize.saturating_add(p.knots().len().saturating_mul(24))))
                .saturating_add(s.ink_profile.as_deref().map_or(0, InkProfile::wire_bound))
                .saturating_add(unk(&s.unknown)),
            PaintEntry::Opaque(o) => 32usize.saturating_add(o.properties.len()),
        }
    }
    fn steps(s: &super::text::StepList) -> usize {
        s.entries.iter().fold(0usize, |a, e| a.saturating_add(match e {
            super::text::StepEntry::Paint(p) => entry(p),
            super::text::StepEntry::Contents { unknown } => 32usize.saturating_add(unk(unknown)),
            super::text::StepEntry::Map { op, unknown } => {
                let extra = match op.as_ref() {
                    super::text::StepOp::Grid { u, v, controls, .. } => u.len().saturating_mul(8).saturating_add(v.len().saturating_mul(8)).saturating_add(controls.len().saturating_mul(16)),
                    _ => 0,
                };
                192usize.saturating_add(extra).saturating_add(unk(unknown))
            }
        }))
    }
    fn balloon(r: &super::text::BalloonRecipe) -> usize {
        let mut b = 64usize;
        for body in r.bodies.iter() {
            let extra = match &body.kind { super::text::BalloonBodyKind::Drawn { geometry, .. } => geo(geometry), _ => 0 };
            b = b.saturating_add(128usize.saturating_add(extra));
        }
        for tail in r.tails.iter() {
            b = b.saturating_add(96usize.saturating_add(geo(&tail.centerline)));
        }
        b
    }
    let name_len = |n: Option<&str>| n.map_or(0, |s| s.len().saturating_add(20));
    match record {
        Record::Path(p) => 320usize
            .saturating_add(name_len(p.name.as_deref()))
            .saturating_add(geo(&p.geometry))
            .saturating_add(p.style.entries.iter().fold(0usize, |a, e| a.saturating_add(entry(e))))
            .saturating_add(p.balloon.as_ref().map_or(0, |b| balloon(b)))
            .saturating_add(p.clip.as_deref().map_or(0, |(g, _)| geo(g)))
            .saturating_add(unk(&p.unknown)),
        Record::Text(t) => 320usize
            .saturating_add(name_len(t.name.as_deref()))
            .saturating_add(t.frame_bytes.len())
            .saturating_add(t.media.len().saturating_mul(10))
            .saturating_add(t.links.len().saturating_mul(10))
            .saturating_add(t.steps.as_ref().map_or(0, |s| steps(s)))
            .saturating_add(unk(&t.unknown)),
        Record::Group(g) => 256usize
            .saturating_add(name_len(g.name.as_deref()))
            .saturating_add(g.steps.as_ref().map_or(0, |s| steps(s)))
            .saturating_add(g.clip.as_deref().map_or(0, |(c, _)| geo(c)))
            .saturating_add(unk(&g.unknown)),
        Record::Opaque(o) => 32usize.saturating_add(o.properties.len()),
        Record::End => 1,
    }
}
fn joins(last: &VectorChunk, next: &VectorChunk) -> bool {
    let next_records = next.records().len();
    next_records < CHUNK_RECORDS / 4
        && last.records().len() + next_records <= CHUNK_RECORDS / 2
        && last.wire_bound.saturating_add(next.wire_bound) <= crate::package::vector_records::MAX_CHUNK_BYTES
}
fn push_packed_res(chunks: &mut Vec<Resource<VectorChunk>>, packed: Resource<VectorChunk>) {
    if let Some(last) = chunks.last_mut() && joins(last, &packed) {
        *last = Resource::new(Arc::new(VectorChunk::new(last.records().iter().chain(packed.records()).cloned().collect())));
    } else {
        chunks.push(packed);
    }
}
fn push_packed(chunks: &mut Vec<Resource<VectorChunk>>, chunk: VectorChunk) {
    if chunk.records().len() > CHUNK_RECORDS || (chunk.records().len() > 1 && !chunk.fits_wire_limit(crate::package::vector_records::MAX_CHUNK_BYTES)) {
        for packed in pack(chunk.records.into_vec()) { push_packed_res(chunks, packed); }
    } else {
        push_packed_res(chunks, Resource::new(Arc::new(chunk)));
    }
}
fn pack(records: Vec<Record>) -> Vec<Resource<VectorChunk>> {
    pack_with_limit(records, crate::package::vector_records::MAX_CHUNK_BYTES)
}
pub(crate) fn pack_with_limit(records: Vec<Record>, max_bytes: usize) -> Vec<Resource<VectorChunk>> {
    if records.is_empty() { return Vec::new(); }
    let pieces = records.len().div_ceil(CHUNK_RECORDS);
    let balanced = records.len().div_ceil(pieces);
    if records.chunks(balanced).all(|slice| slice.iter().map(record_wire_bound).fold(0usize, usize::saturating_add) <= max_bytes) {
        let mut out = Vec::with_capacity(pieces);
        let mut iter = records.into_iter();
        while iter.len() > 0 {
            out.push(Resource::new(Arc::new(VectorChunk::new(iter.by_ref().take(balanced).collect()))));
        }
        return out;
    }
    let mut scratch = Vec::new();
    let mut lens = Vec::with_capacity(records.len());
    let mut total = 0usize;
    for record in &records {
        scratch.clear();
        crate::package::vector_records::encode_record(&mut scratch, record);
        lens.push(scratch.len());
        total = total.saturating_add(scratch.len());
    }
    let max_per_chunk = if total <= max_bytes { balanced } else { CHUNK_RECORDS };
    let mut out = Vec::new();
    let mut cur = Vec::new();
    let mut cur_bytes = 0usize;
    for (record, rec_len) in records.into_iter().zip(lens) {
        if !cur.is_empty() && (cur.len() >= max_per_chunk || cur_bytes.saturating_add(rec_len) > max_bytes) {
            out.push(Resource::new(Arc::new(VectorChunk::new(std::mem::take(&mut cur)))));
            cur_bytes = 0;
        }
        cur.push(record);
        cur_bytes = cur_bytes.saturating_add(rec_len);
    }
    if !cur.is_empty() { out.push(Resource::new(Arc::new(VectorChunk::new(cur)))); }
    out
}

fn object_uses_newer_required(chunks: &[Resource<VectorChunk>], slots: &[Slot]) -> bool {
    chunks_use_newer_required(chunks)
        || slots.iter().any(|s| matches!(s, Slot::TextStory(_) | Slot::TextResult(_)))
}
pub(crate) fn raw_balloon_v14(path: &PathItem) -> Option<&[u8]> {
    path.unknown.iter().flat_map(|u| u.iter())
        .find(|p| p.tag == crate::package::vector_records::LIVE_SHAPE && p.value.first() == Some(&5))
        .map(|p| p.value.as_ref())
}
pub(crate) fn same_frozen_bytes(a: &Resource<[u8]>, b: &Resource<[u8]>) -> bool {
    a.id() == b.id()
        && (a.same_owner(b)
            || (a == b && match (a.encoded_if_ready(), b.encoded_if_ready()) {
                (None, None) => true,
                (Some(ea), Some(eb)) => ea.encoding == eb.encoding && ea.bytes == eb.bytes,
                _ => false,
            }))
}
pub(crate) fn same_frozen_slot(a: Option<&Slot>, b: Option<&Slot>) -> bool {
    match (a, b) {
        (Some(Slot::TextStory(a)), Some(Slot::TextStory(b)))
        | (Some(Slot::TextResult(a)), Some(Slot::TextResult(b))) => same_frozen_bytes(a, b),
        (Some(Slot::Image(a)), Some(Slot::Image(b))) => a.id() == b.id() && (a.same_owner(b) || a.identity_matches(b)),
        (Some(Slot::Resource(a)), Some(Slot::Resource(b))) => a.id == b.id && (Arc::ptr_eq(a, b) || a.same_content(b)),
        (None, None) => true,
        _ => false,
    }
}

#[derive(Clone, Debug)]
pub(crate) struct GroupNode {
    pub parent: Option<u32>,
    pub depth: u16,
    pub placement: Affine64,
    pub clip: Option<Arc<(PathGeometry, FillRule)>>,
    pub steps: Option<Arc<super::text::StepList>>,
}
impl GroupNode {
    pub(crate) fn linear_step(&self) -> Option<Affine64> {
        self.steps.as_ref().map_or(Some(Affine64::default()), |s| s.linear_step())
    }
}
impl super::text::StepList {
    pub(crate) fn linear_step(&self) -> Option<Affine64> {
        let mut acc = Affine64::default();
        for e in self.entries.iter() {
            if let super::text::StepEntry::Map { op, .. } = e {
                match op.as_ref() { super::text::StepOp::Affine(m) => acc = crate::package::text_frame::valid_affine(m.compose(acc))?, _ => return None }
            }
        }
        Some(acc)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ItemTree {
    pub groups: Vec<GroupNode>,
    pub parents: std::collections::HashMap<ItemId, Option<u32>, IdBuild>,
}

impl ItemTree {
    pub(crate) fn from_chunks(chunks: &[Resource<VectorChunk>]) -> Self {
        let total: usize = chunks.iter().map(|c| c.records().len()).sum();
        let mut groups = Vec::new();
        let mut parents = std::collections::HashMap::with_capacity_and_hasher(total, IdBuild::default());
        let mut stack: Vec<u32> = Vec::new();
        for chunk in chunks {
            for record in chunk.records() {
                match record {
                    Record::Path(p) => { parents.insert(p.id, stack.last().copied()); }
                    Record::Text(t) => { parents.insert(t.id, stack.last().copied()); }
                    Record::Group(g) => {
                        let parent = stack.last().copied();
                        parents.insert(g.id, parent);
                        let idx = groups.len() as u32;
                        groups.push(GroupNode { parent, depth: stack.len() as u16, placement: g.placement, clip: g.clip.clone(), steps: g.steps.clone() });
                        stack.push(idx);
                    }
                    Record::Opaque(o) => {
                        let parent = stack.last().copied();
                        if o.id != 0 { parents.insert(ItemId(o.id), parent); }
                        if o.kind & PARENT != 0 {
                            let idx = groups.len() as u32;
                            groups.push(GroupNode { parent, depth: stack.len() as u16, placement: Affine64::default(), clip: None, steps: None });
                            stack.push(idx);
                        }
                    }
                    Record::End => { stack.pop(); }
                }
            }
        }
        Self { groups, parents }
    }

    pub(crate) fn lca_branches(&self, a: ItemId, b: ItemId) -> Option<(Vec<u32>, Vec<u32>, Option<u32>)> {
        let mut pa = *self.parents.get(&a)?;
        let mut pb = *self.parents.get(&b)?;
        let (mut branch_a, mut branch_b) = (Vec::new(), Vec::new());
        while pa != pb {
            let da = pa.map_or(0, |i| self.groups[i as usize].depth + 1);
            let db = pb.map_or(0, |i| self.groups[i as usize].depth + 1);
            if da >= db {
                let i = pa.unwrap();
                branch_a.push(i);
                pa = self.groups[i as usize].parent;
            }
            if db >= da {
                let i = pb.unwrap();
                branch_b.push(i);
                pb = self.groups[i as usize].parent;
            }
        }
        branch_a.reverse();
        branch_b.reverse();
        Some((branch_a, branch_b, pa))
    }
}
