use super::{ItemId, PaintEntry, Record, Stroke, VectorObject, map::PlaneMap, region::Ring, tree::text_unplaced_bounds};
use crate::authored::{Affine64, text::*};
use std::sync::Arc;

type Point = [f64; 2];
type Bounds = [f64; 4];

pub const BEND_STYLES: u8 = 15;

pub(super) fn corners([x0, y0, x1, y1]: Bounds) -> [Point; 4] { [[x0, y0], [x1, y0], [x1, y1], [x0, y1]] }
fn rect([x0, y0, x1, y1]: Bounds) -> [f64; 4] { [x0, y0, if x1 > x0 { x1 - x0 } else { 1. }, if y1 > y0 { y1 - y0 } else { 1. }] }
pub(super) fn around(points: impl IntoIterator<Item = Point>) -> Option<Bounds> {
    points.into_iter().fold(None, |bounds, [x, y]| Some(super::union(bounds, [x, y, x, y])))
}

fn mapped(maps: &[PlaneMap], room: Bounds) -> Vec<Point> {
    let tolerance = (room[2] - room[0]).max(room[3] - room[1]).max(1.) / 1024.;
    maps.iter().fold(Ring::simple(corners(room).into()), |ring, map| map.map_ring(&ring, tolerance)).points
}

pub(super) fn line_bands(result: &TextResult) -> Option<Bounds> {
    around(result.clusters.iter().filter(|cluster| cluster.source.aux.is_none()).filter_map(|cluster| Some((cluster, result.fragments.get(usize::try_from(cluster.fragment).ok()?)?)))
        .flat_map(|(cluster, line)| {
            let ([x, y], [dx, dy], [along, down]) = (cluster.origin, cluster.advance, line.tangent);
            let edge = |by: f64| [x + down * by, y - along * by];
            let ([ax, ay], [bx, by]) = (edge(line.ascent), edge(-line.descent));
            [[ax, ay], [ax + dx, ay + dy], [bx, by], [bx + dx, by + dy]]
        }))
}

fn words_room(frame: &Frame, result: &TextResult) -> Option<Bounds> {
    match (frame.kind, frame.size) {
        (FrameKind::Box, Some([width, height])) if frame.sizing != Some(BoxSizing::AutoBlock) => Some([0., 0., width, height]),
        _ => line_bands(result),
    }
}

pub fn origin_shift(from: Affine64, to: Affine64) -> Point {
    if from == to || from.0[..4] != to.0[..4] { return [0.; 2]; }
    from.inverse().map_or([0.; 2], |inverse| inverse.map([to.0[4], to.0[5]]))
}

fn stay_put(op: &StepOp, by: Point) -> StepOp {
    let point = |[x, y]: Point| [x - by[0], y - by[1]];
    let area = |[x, y, w, h]: [f64; 4]| [x - by[0], y - by[1], w, h];
    let mut op = op.clone();
    match &mut op {
        StepOp::Affine(map) => *map = Affine64([1., 0., 0., 1., -by[0], -by[1]]).compose(*map).compose(Affine64([1., 0., 0., 1., by[0], by[1]])),
        StepOp::Bend { rect, .. } => *rect = area(*rect),
        StepOp::Perspective { rect, corners } => (*rect, *corners) = (area(*rect), corners.map(point)),
        StepOp::Grid { rect, controls, .. } => (*rect, *controls) = (area(*rect), controls.iter().copied().map(point).collect()),
    }
    op
}

fn has_extent([x0, y0, x1, y1]: &Bounds) -> bool { x1 > x0 && y1 > y0 }

fn carried([x, y, w, h]: [f64; 4], from: Bounds, to: Bounds) -> [f64; 4] {
    let along = |axis: usize, start: f64, length: f64| {
        let (was, now) = (from[axis + 2] - from[axis], to[axis + 2] - to[axis]);
        (to[axis] + (start - from[axis]) / was * now, length / was * now)
    };
    let ((x, w), (y, h)) = (along(0, x, w), along(1, y, h));
    [x, y, w, h]
}

pub(super) fn steps_for_words(text: &TextItem, by: Point, frame: &Frame, result: &TextResult) -> Option<Arc<StepList>> {
    let with_ops = |steps: &StepList, change: &mut dyn FnMut(&StepOp) -> StepOp| {
        Arc::new(StepList::new(steps.entries.iter().map(|entry| match entry {
            StepEntry::Map { op, unknown } => StepEntry::Map { op: Arc::new(change(op)), unknown: unknown.clone() },
            _ => entry.clone(),
        }).collect()))
    };
    let steps = text.steps.as_ref()?;
    let steps = if by == [0.; 2] { steps.clone() } else { with_ops(steps, &mut |op| stay_put(op, by)) };
    let TextState::Editable { frame: old_frame, result: Some(old), .. } = &text.state else { return Some(steps) };
    let mut was = words_room(old_frame, old).map(|[x0, y0, x1, y1]| [x0 - by[0], y0 - by[1], x1 - by[0], y1 - by[1]]).filter(has_extent);
    let laid_out = old.playback.mode() == ResultMode::Native;
    let Some(mut now) = words_room(frame, result).filter(|room| has_extent(room) && (was.is_some() || laid_out) && steps.entries.iter().any(is_bend)) else { return Some(steps) };
    let after = |op: &StepOp, room: Bounds| PlaneMap::new(op).and_then(|map| around(mapped(&[map], room)));
    Some(with_ops(&steps, &mut |old| {
        let mut op = old.clone();
        if let StepOp::Bend { rect: area, .. } = &mut op { *area = was.map_or_else(|| rect(now), |was| carried(*area, was, now)); }
        was = was.and_then(|room| after(old, room)).filter(has_extent);
        now = after(&op, now).unwrap_or(now);
        op
    }))
}

#[derive(Clone)]
pub struct TextPlane { by: Point, maps: Vec<(PlaneMap, Bounds)>, place: Affine64 }
impl TextPlane {
    pub fn new(maps: Vec<PlaneMap>, mut room: Bounds, place: Affine64) -> Self {
        let maps = maps.into_iter().map(|map| {
            let covered = room;
            room = around(mapped(std::slice::from_ref(&map), room)).unwrap_or(room);
            (map, covered)
        }).collect();
        Self { by: [0.; 2], maps, place }
    }
    pub fn from_corner(self, by: Point) -> Self { Self { by, place: self.place.compose(Affine64([1., 0., 0., 1., -by[0], -by[1]])), ..self } }
    pub fn is_flat(&self) -> bool { self.maps.is_empty() }
    fn through(&self, [x, y]: Point, step: fn(&PlaneMap, Point) -> Option<Point>) -> Option<Point> {
        self.maps.iter().try_fold([x + self.by[0], y + self.by[1]], |p, (map, _)| step(map, p)).map(|p| self.place.map(p))
    }
    pub fn map(&self, p: Point) -> Option<Point> { self.through(p, PlaneMap::map) }
    pub fn map_caret(&self, ends: [Point; 2]) -> Option<[Point; 2]> {
        let [from, to] = ends.map(|end| self.through(end, PlaneMap::map_nearest_drawn));
        Some([from?, to?])
    }
    pub fn unmap(&self, p: Point) -> Option<Point> {
        let [x, y] = self.maps.iter().rev().try_fold(self.place.inverse()?.map(p), |p, (map, room)| map.unmap(p, *room))?;
        Some([x - self.by[0], y - self.by[1]])
    }
    pub fn derivative(&self, [x, y]: Point) -> Option<Affine64> {
        let mut at = [x + self.by[0], y + self.by[1]];
        let mut acc = Affine64::default();
        for (map, _) in &self.maps {
            let j = map.jacobian(at)?;
            at = map.map(at)?;
            acc = j.compose(acc);
        }
        let linear = Affine64([self.place.0[0], self.place.0[1], self.place.0[2], self.place.0[3], 0., 0.]);
        let total = linear.compose(acc);
        total.validate().ok().map(|()| total)
    }
    pub fn unmap_near(&self, p: Point, from: Point) -> Option<Point> {
        let area = |m: Affine64| m.0[0] * m.0[3] - m.0[1] * m.0[2];
        let sign = area(self.derivative(from)?);
        let mut at = from;
        for _ in 0..8 {
            let cur = self.map(at)?;
            let miss = [p[0] - cur[0], p[1] - cur[1]];
            if miss[0].hypot(miss[1]) < 1e-6 { return Some(at); }
            let j = self.derivative(at)?;
            if area(j) * sign <= 0. { return None; }
            let step = j.inverse()?.map_vector(miss);
            at = [at[0] + step[0], at[1] + step[1]];
            if !at[0].is_finite() || !at[1].is_finite() { return None; }
        }
        let cur = self.map(at)?;
        let j = self.derivative(at)?;
        (area(j) * sign > 0. && (p[0] - cur[0]).hypot(p[1] - cur[1]) < 1e-3).then_some(at)
    }
    pub fn one_to_one(&self, [x0, y0, x1, y1]: Bounds) -> bool {
        let mut cur = [x0 + self.by[0], y0 + self.by[1], x1 + self.by[0], y1 + self.by[1]];
        for (map, _) in &self.maps {
            if !super::region::map_is_simple_on(map, cur) { return false; }
            let Some(next) = around(mapped(std::slice::from_ref(map), cur)) else { return false; };
            cur = next;
        }
        true
    }
}

pub fn affine_at_middle(maps: Vec<PlaneMap>, area: Bounds) -> Option<Affine64> {
    match maps.as_slice() {
        [] => return Some(Affine64::default()),
        [PlaneMap::Affine(place)] => return Some(*place),
        _ => {}
    }
    let middle = [(area[0] + area[2]) * 0.5, (area[1] + area[3]) * 0.5];
    let plane = TextPlane::new(maps, area, Affine64::default());
    let (turned, at) = (plane.derivative(middle)?, plane.map(middle)?);
    let from = turned.map(middle);
    Some(Affine64([1., 0., 0., 1., at[0] - from[0], at[1] - from[1]]).compose(turned))
}

fn is_bend(entry: &StepEntry) -> bool { matches!(entry, StepEntry::Map { op, .. } if matches!(**op, StepOp::Bend { .. })) }
fn is_wall(entry: &StepEntry) -> bool { matches!(entry, StepEntry::Map { op, .. } if matches!(**op, StepOp::Perspective { .. })) }
fn outline_index(entries: &[StepEntry]) -> Option<usize> {
    let before = entries.iter().position(|e| matches!(e, StepEntry::Contents { .. }))?;
    entries[..before].iter().rposition(|e| matches!(e, StepEntry::Paint(PaintEntry::Stroke(_))))
}

impl TextItem {
    fn shown_steps(&self) -> Option<&StepList> {
        let playback = match &self.state {
            TextState::Editable { result, .. } => result.as_ref().map(|result| &result.playback),
            TextState::Settled { playback } => playback.as_deref(),
        };
        self.steps.as_deref().filter(|_| playback.is_some_and(|playback| playback.mode() != ResultMode::SourcePixels))
    }

    pub fn maps(&self) -> Vec<PlaneMap> { PlaneMap::of(self.shown_steps()).unwrap_or_default() }

    pub fn maps_under_picture(&self) -> Option<Vec<PlaneMap>> {
        if self.shown_steps().is_some() { return None; }
        PlaneMap::of(self.steps.as_deref()).filter(|maps| !maps.is_empty())
    }

    pub(super) fn outline(&self, room: Bounds) -> Option<Vec<Point>> {
        let maps = self.maps();
        (!maps.is_empty()).then(|| mapped(&maps, room))
    }

    pub fn maps_after_bend(&self) -> Vec<PlaneMap> { self.maps_after(self.steps.as_deref().and_then(|steps| steps.entries.iter().position(is_bend))) }

    pub fn maps_after_corners(&self) -> Vec<PlaneMap> {
        let entries = self.steps.as_deref().map_or(&[][..], |steps| &steps.entries);
        entries.iter().rposition(is_wall).map_or_else(Vec::new, |at| self.maps_after(Some(at)))
    }

    fn maps_after(&self, at: Option<usize>) -> Vec<PlaneMap> {
        let entries = self.steps.as_deref().map_or(&[][..], |steps| &steps.entries);
        entries[at.map_or(0, |at| at + 1)..].iter().filter_map(|entry| match entry { StepEntry::Map { op, .. } => PlaneMap::new(op), _ => None }).collect()
    }

    pub fn bend(&self) -> Option<&StepOp> {
        self.steps.iter().flat_map(|steps| steps.entries.iter()).find(|entry| is_bend(entry)).and_then(|entry| match entry { StepEntry::Map { op, .. } => Some(&**op), _ => None })
    }

    pub fn corners(&self) -> Option<[Point; 4]> { self.wall().map(|(_, corners)| corners) }

    fn wall(&self) -> Option<([f64; 4], [Point; 4])> {
        let entries = self.steps.as_deref().map_or(&[][..], |steps| &steps.entries);
        entries.iter().rev().find(|entry| is_wall(entry)).and_then(|entry| match entry {
            StepEntry::Map { op, .. } => if let StepOp::Perspective { rect, corners } = &**op { Some((*rect, *corners)) } else { None },
            _ => None,
        }).or_else(|| {
            let TextState::Editable { frame, result: Some(result), .. } = &self.state else { return None };
            let [x, y, w, h] = rect(around(mapped(&self.maps(), words_room(frame, result)?))?);
            Some(([x, y, w, h], self::corners([x, y, x + w, y + h])))
        })
    }

    pub fn bent(&self, style: u8, vertical: bool, bend: f64) -> Option<StepOp> {
        if let Some(StepOp::Bend { hd, vd, rect, .. }) = self.bend() { return Some(StepOp::Bend { style, vertical, bend, hd: *hd, vd: *vd, rect: *rect }); }
        let TextState::Editable { frame, result: Some(result), .. } = &self.state else { return None };
        Some(StepOp::Bend { style, vertical, bend, hd: 0., vd: 0., rect: rect(words_room(frame, result)?) })
    }

    fn with_step(&self, wanted: fn(&StepEntry) -> bool, op: Option<StepOp>, first: bool) -> Option<Arc<StepList>> {
        let mut entries: Vec<StepEntry> = self.steps.as_ref().map_or_else(|| vec![StepEntry::Contents { unknown: None }], |steps| steps.entries.to_vec());
        let Some(op) = op.map(Arc::new) else {
            entries.retain(|entry| !wanted(entry));
            return Some(Arc::new(StepList::new(entries)));
        };
        let at = if first { entries.iter().position(wanted) } else { entries.iter().rposition(wanted) };
        match at {
            Some(at) => if let StepEntry::Map { op: old, .. } = &mut entries[at] { *old = op; },
            None => entries.insert(if first { 0 } else { entries.len() }, StepEntry::Map { op, unknown: None }),
        }
        Some(Arc::new(StepList::new(entries)))
    }

    pub fn outline_stroke(&self) -> Option<&Stroke> {
        let entries = &self.steps.as_deref()?.entries;
        if let StepEntry::Paint(PaintEntry::Stroke(stroke)) = &entries[outline_index(entries)?] { Some(stroke) } else { None }
    }

    pub fn with_outline_stroke(&self, stroke: Option<Stroke>) -> Option<Arc<StepList>> {
        let mut entries = self.steps.as_ref().map_or_else(|| vec![StepEntry::Contents { unknown: None }], |s| s.entries.to_vec());
        match (outline_index(&entries), stroke) {
            (Some(at), Some(next)) => entries[at] = StepEntry::Paint(PaintEntry::Stroke(next)),
            (Some(at), None) => { entries.remove(at); }
            (None, Some(next)) => {
                let contents = entries.iter().position(|e| matches!(e, StepEntry::Contents { .. }))?;
                entries.insert(contents, StepEntry::Paint(PaintEntry::Stroke(next)));
            }
            (None, None) => return None,
        }
        Some(Arc::new(StepList::new(entries)))
    }
}

impl VectorObject {
    pub fn text_item(&self, id: ItemId) -> Option<&TextItem> { self.find(id).and_then(|at| self.record(at)).and_then(Record::text) }
    pub fn path_item(&self, id: ItemId) -> Option<&super::PathItem> { self.find(id).and_then(|at| self.record(at)).and_then(Record::path) }

    pub fn set_text_outline(&self, id: ItemId, stroke: Option<Stroke>) -> Result<Self, &'static str> { self.set_text_outlines([(id, stroke)]) }

    pub fn set_text_outlines(&self, outlines: impl IntoIterator<Item = (ItemId, Option<Stroke>)>) -> Result<Self, &'static str> {
        let mut changed = Vec::new();
        for (id, stroke) in outlines {
            if let Some(steps) = self.text_item(id).ok_or("Item is not a text")?.with_outline_stroke(stroke) { changed.push((id, Some(steps))); }
        }
        if changed.is_empty() { Ok(self.clone()) } else { self.set_items_steps(changed) }
    }

    pub fn bend_text(&self, id: ItemId, bend: Option<(u8, bool, f64)>) -> Result<Self, &'static str> {
        let text = self.text_item(id).ok_or("Item is not a text")?;
        let bend = bend.map(|(style, vertical, bend)| text.bent(style, vertical, bend).ok_or("The words have no layout")).transpose()?;
        self.set_item_steps(id, text.with_step(is_bend, bend, true))
    }

    pub fn distort_text(&self, id: ItemId, corners: Option<[Point; 4]>) -> Result<Self, &'static str> {
        let text = self.text_item(id).ok_or("Item is not a text")?;
        let wall = corners.map(|corners| text.wall().map(|(rect, _)| StepOp::Perspective { rect, corners }).ok_or("The words have no layout")).transpose()?;
        self.set_item_steps(id, text.with_step(is_wall, wall, false))
    }

    pub fn text_room(&self, id: ItemId) -> Option<Bounds> { text_unplaced_bounds(self.text_item(id)?, self.slots()) }
}

impl VectorObject {
    pub fn text_outline(&self, id: ItemId) -> Option<Vec<Point>> {
        let room = self.text_room(id)?;
        Some(self.text_item(id)?.outline(room).unwrap_or_else(|| corners(room).into()))
    }
}

pub(super) fn outline_near(outline: &[Point], [x, y]: Point, reach: f64) -> bool {
    let edges = || outline.iter().zip(outline.iter().cycle().skip(1));
    let winding: i32 = edges().map(|(a, b)| {
        let side = (b[0] - a[0]) * (y - a[1]) - (x - a[0]) * (b[1] - a[1]);
        i32::from(a[1] <= y && b[1] > y && side > 0.) - i32::from(a[1] > y && b[1] <= y && side < 0.)
    }).sum();
    winding != 0 || edges().any(|(a, b)| {
        let along = [b[0] - a[0], b[1] - a[1]];
        let t = (((x - a[0]) * along[0] + (y - a[1]) * along[1]) / (along[0] * along[0] + along[1] * along[1]).max(f64::MIN_POSITIVE)).clamp(0., 1.);
        (a[0] + along[0] * t - x).hypot(a[1] + along[1] * t - y) <= reach
    })
}

#[cfg(test)]
#[path = "shape_tests.rs"]
mod tests;
