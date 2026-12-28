use super::{
    Affine64, Anchor, AnchorKind, Fill, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Segment, Stroke, Style, Subpath, VectorObject,
    map::PlaneMap,
    outline::{cross, dot, sub},
    shape::corners,
    region::{DirectedShape, Ring, flatten_outline, stroke_rings, union_components, union_shapes},
};
use crate::authored::text::*;
use std::{collections::HashMap, sync::Arc};

const OFF_BY: f64 = 1. / 128.;
const PICTURE: &str = "The letters are drawn with pictures";
const UNKNOWN_PAINT: &str = "The letters have a color that paths cannot have";

type Point = [f64; 2];
type Bounds = [f64; 4];

struct Letter { outline: u64, place: Affine64, shape: DirectedShape, curves: Vec<Vec<Segment>>, room: Bounds }

struct Edges<'a> { alone: Vec<(&'a Letter, bool)>, joined: Vec<Ring> }

type Strokes = HashMap<(u64, [u32; 4]), Vec<Ring>>;

struct LetterPaths<'a> { playback: &'a TextPlayback, maps: Vec<PlaneMap>, placement: Affine64, silhouette: Bounds, next: u64 }

fn around(points: impl IntoIterator<Item = Point>) -> Bounds { super::shape::around(points).unwrap_or([0.; 4]) }
fn room_of(rings: &[Ring]) -> Bounds { around(rings.iter().flat_map(|ring| ring.points.iter().copied())) }
fn area(rings: &[Ring]) -> f64 { rings.iter().map(Ring::signed_area).sum() }
fn straight(from: Point, to: Point) -> Segment { Segment { from, control: [from, to], to } }
fn reversed(contour: &[Segment]) -> Vec<Segment> {
    contour.iter().rev().map(|segment| Segment { from: segment.to, control: [segment.control[1], segment.control[0]], to: segment.from }).collect()
}

fn even_scale(map: Affine64) -> Option<f64> {
    let [a, b, c, d, ..] = map.0;
    let (along, down) = (a.hypot(b), c.hypot(d));
    ((along - down).abs() <= along * 1e-6 && (a * c + b * d).abs() <= along * down * 1e-6).then_some(along)
}

fn crowded(rooms: &mut [Bounds], reach: f64) -> bool {
    rooms.sort_by(|a, b| a[0].total_cmp(&b[0]));
    (0..rooms.len()).any(|at| rooms[at + 1..].iter().take_while(|next| next[0] < rooms[at][2] + 2. * reach).any(|next| next[1] < rooms[at][3] + 2. * reach && rooms[at][1] < next[3] + 2. * reach))
}

fn whole(letter: &Letter) -> Vec<Ring> { union_shapes(std::slice::from_ref(&letter.shape)) }
fn edges(letters: &[Letter]) -> Edges<'_> {
    let (mut alone, mut joined, mut clear) = (Vec::with_capacity(letters.len()), Vec::new(), HashMap::new());
    let same = |rings: &[Ring], parts: &[DirectedShape]| {
        let (count, size) = parts.iter().fold((0, 0.), |(count, size), part| (count + part.rings.len(), size + area(&part.rings)));
        rings.len() == count && (area(rings) - size).abs() <= size.abs() * 1e-3
    };
    for group in union_components(&letters.iter().map(|letter| letter.room).collect::<Vec<_>>()) {
        if group.len() > 1 {
            let parts: Vec<DirectedShape> = group.iter().map(|at| DirectedShape { rings: whole(&letters[*at]), rule: FillRule::NonZero }).collect();
            let rings = union_shapes(&parts);
            if !same(&rings, &parts) { joined.extend(rings); continue; }
        }
        alone.extend(group.into_iter().map(|at| &letters[at]).map(|letter| {
            (letter, *clear.entry(letter.outline).or_insert_with(|| same(&whole(letter), std::slice::from_ref(&letter.shape))))
        }));
    }
    Edges { alone, joined }
}

fn thinned(ring: &Ring, off_by: f64) -> Ring {
    fn keep(points: &[Point], [from, to]: [usize; 2], off_by: f64, kept: &mut Vec<Point>) {
        let (start, along) = (points[from], sub(points[to % points.len()], points[from]));
        let off = |p: Point| {
            let by = sub(p, start);
            let t = (dot(by, along) / dot(along, along).max(f64::MIN_POSITIVE)).clamp(0., 1.);
            (by[0] - along[0] * t).hypot(by[1] - along[1] * t)
        };
        match (from + 1..to).map(|at| (at, off(points[at]))).max_by(|a, b| a.1.total_cmp(&b.1)) {
            Some((at, by)) if by > off_by => { keep(points, [from, at], off_by, kept); keep(points, [at, to], off_by, kept); }
            _ => kept.push(start),
        }
    }
    let (points, mut kept) = (&ring.points, Vec::new());
    let from_first = |at: &usize| { let [x, y] = sub(points[*at], points[0]); x.hypot(y) };
    let Some(far) = (1..points.len()).max_by(|a, b| from_first(a).total_cmp(&from_first(b))) else { return ring.clone() };
    keep(points, [0, far], off_by, &mut kept);
    keep(points, [far, points.len()], off_by, &mut kept);
    Ring::simple(kept)
}
fn outlined(rings: &[Ring], stroke: &Stroke, tolerance: f64) -> Vec<Ring> {
    stroke_rings(rings, stroke, tolerance).iter().map(|ring| thinned(ring, tolerance)).collect()
}
fn solid(style: &Style) -> bool {
    !style.translucent() && matches!(&*style.entries, [PaintEntry::Fill(Fill { paint: Paint::Color { .. }, .. }) | PaintEntry::Stroke(Stroke { paint: Paint::Color { .. }, .. })])
}

fn contour_segments(contour: &OutlineContour, place: Affine64) -> Vec<Segment> {
    let point = |[x, y]: [f32; 2]| place.map([f64::from(x), f64::from(y)]);
    let mut last = point(contour.start);
    let mut out: Vec<Segment> = contour.segments.iter().map(|segment| {
        let next = match *segment {
            OutlineSegment::Line(to) => straight(last, point(to)),
            OutlineSegment::Cubic(leaving, arriving, to) => Segment { from: last, control: [point(leaving), point(arriving)], to: point(to) },
        };
        last = next.to;
        next
    }).collect();
    if last != point(contour.start) { out.push(straight(last, point(contour.start))); }
    out
}

fn subpath(contour: &[Segment]) -> Subpath {
    let anchors: Vec<Anchor> = contour.iter().enumerate().map(|(at, segment)| {
        let before = &contour[(at + contour.len() - 1) % contour.len()];
        let (arriving, leaving) = (sub(before.control[1], segment.from), sub(segment.control[0], segment.from));
        let lengths = arriving[0].hypot(arriving[1]) * leaving[0].hypot(leaving[1]);
        let smooth = lengths > 0. && dot(arriving, leaving) < 0. && cross(arriving, leaving).abs() < lengths * 0.02;
        Anchor::new(segment.from, arriving, leaving, if smooth { AnchorKind::SMOOTH } else { AnchorKind::CORNER })
    }).collect();
    Subpath::new(&anchors, true)
}

fn placed_paint(paint: &Paint, place: Option<Affine64>, silhouette: Bounds) -> Result<Paint, &'static str> {
    match paint {
        Paint::Color { color, .. } => Ok(Paint::color(*color)),
        Paint::Gradient { gradient, .. } => {
            let place = place.ok_or(UNKNOWN_PAINT)?;
            let [x0, y0, x1, y1] = silhouette;
            let side = |from: f64, to: f64| if to > from { to - from } else { 1. };
            let onto = if gradient.box_mode == GradientBox::Absolute { Affine64::default() } else { Affine64([side(x0, x1), 0., 0., side(y0, y1), x0, y0]) };
            let transform = place.compose(onto).compose(gradient.transform);
            Ok(Paint::Gradient { gradient: Arc::new(Gradient { box_mode: GradientBox::Absolute, transform, ..(**gradient).clone() }), unknown: None })
        }
        Paint::Opaque(_) => Err(UNKNOWN_PAINT),
    }
}

impl LetterPaths<'_> {
    fn stretch(&self, stage: usize, mut room: Bounds) -> f64 {
        let maps: f64 = self.maps[stage..].iter().map(|map| {
            let by = map.stretch(room);
            room = around(map.map_ring(&Ring::simple(corners(room).into()), 1.).points);
            by
        }).product();
        (maps * self.placement.max_scale()).max(1e-6)
    }
    fn after(&self, stage: usize) -> Option<Affine64> {
        let maps = self.maps[stage..].iter().try_fold(Affine64::default(), |all, map| if let PlaneMap::Affine(map) = map { Some(map.compose(all)) } else { None })?;
        Some(self.placement.compose(maps))
    }
    fn letter(&self, index: u64, stage: usize) -> Result<Letter, &'static str> {
        let instance = usize::try_from(index).ok().and_then(|at| self.playback.instances.get(at)).ok_or("The letters are damaged")?;
        let outline = usize::try_from(instance.outline).ok().and_then(|at| self.playback.outlines.get(at)).ok_or("The letters are damaged")?;
        let curves: Vec<Vec<Segment>> = outline.contours.iter().map(|contour| contour_segments(contour, instance.transform)).collect();
        let room = around(curves.iter().flatten().flat_map(|segment| [segment.from, segment.control[0], segment.control[1], segment.to]));
        let tolerance = OFF_BY / self.stretch(0, room);
        let mut edge = 0;
        let mut shape = flatten_outline(outline, |p| instance.transform.map(p), tolerance, &mut edge);
        for map in &self.maps[..stage] { shape.rings = shape.rings.iter().map(|ring| map.map_ring(ring, tolerance)).collect(); }
        let back = area(&shape.rings) < 0.;
        let curves = curves.iter().map(|contour| {
            let contour = if back { reversed(contour) } else { contour.clone() };
            let mapped = self.maps.iter().fold(contour, |contour, map| map.map_curves(&contour, tolerance));
            mapped.iter().map(|segment| segment.map(|p| self.placement.map(p))).filter(|segment| !segment.is_line() || segment.from != segment.to).collect::<Vec<_>>()
        }).filter(|contour| !contour.is_empty()).collect();
        if back { for ring in &mut shape.rings { ring.points.reverse(); } }
        Ok(Letter { outline: instance.outline, place: instance.transform, room: room_of(&shape.rings), shape, curves })
    }
    fn path(&mut self, subpaths: Vec<Subpath>, rule: FillRule, style: Style, out: &mut Vec<Record>) -> Result<(), &'static str> {
        if subpaths.is_empty() { return Ok(()); }
        let id = ItemId(self.next);
        self.next = self.next.checked_add(1).ok_or("No vector item identities remain")?;
        out.push(Record::Path(PathItem { fill_rule: rule, ..PathItem::new(id, Arc::new(PathGeometry::new(subpaths)?), Arc::new(style)) }));
        Ok(())
    }
    fn placed_rings(&self, rings: &[Ring], stage: usize) -> Vec<Subpath> {
        let tolerance = OFF_BY / self.stretch(stage, room_of(rings));
        rings.iter().filter_map(|ring| {
            let mapped = self.maps[stage..].iter().fold(ring.clone(), |ring, map| map.map_ring(&ring, tolerance));
            let anchors: Vec<Anchor> = mapped.points.iter().map(|p| Anchor::corner(self.placement.map(*p))).collect();
            (anchors.len() > 2).then(|| Subpath::new(&anchors, true))
        }).collect()
    }
    fn rings_path(&mut self, rings: &[Ring], stage: usize, paint: Paint, out: &mut Vec<Record>) -> Result<(), &'static str> {
        self.path(self.placed_rings(rings, stage), FillRule::NonZero, Style::new(vec![PaintEntry::Fill(Fill { paint, unknown: None })]), out)
    }
    fn stroked(&self, letter: &Letter, stage: usize, stroke: &Stroke, tolerance: f64, known: &mut Strokes) -> Vec<Ring> {
        let [a, b, c, d, ..] = letter.place.0;
        let size = even_scale(letter.place).map_or([a, b, c, d], |scale| [scale, 0., 0., scale]).map(|side| side as f32);
        let upright = { let [a, b, c, d] = size.map(f64::from); Affine64([a, b, c, d, 0., 0.]) };
        let Some(turn) = upright.inverse().filter(|_| stage == 0).map(|back| letter.place.compose(back)) else { return outlined(&whole(letter), stroke, tolerance) };
        let outline = usize::try_from(letter.outline).ok().and_then(|at| self.playback.outlines.get(at));
        known.entry((letter.outline, size.map(f32::to_bits)))
            .or_insert_with(|| outline.map_or_else(Vec::new, |outline| outlined(&union_shapes(&[flatten_outline(outline, |p| upright.map(p), tolerance, &mut 0)]), stroke, tolerance)))
            .iter().map(|ring| ring.map_affine(turn)).collect()
    }
    fn letters_path(&mut self, letters: &[Letter], apart: bool, stage: usize, style: Style, out: &mut Vec<Record>) -> Result<(), &'static str> {
        if apart || solid(&style) {
            for letter in letters.iter().rev() { self.path(letter.curves.iter().map(|contour| subpath(contour)).collect(), letter.shape.rule, style.clone(), out)?; }
            return Ok(());
        }
        if letters.iter().all(|letter| letter.shape.rule == FillRule::NonZero) {
            return self.path(letters.iter().flat_map(|letter| &letter.curves).map(|contour| subpath(contour)).collect(), FillRule::NonZero, style, out);
        }
        let shapes: Vec<DirectedShape> = letters.iter().map(|letter| letter.shape.clone()).collect();
        let [PaintEntry::Fill(fill)] = &*style.entries else { return Err(UNKNOWN_PAINT) };
        self.rings_path(&union_shapes(&shapes), stage, fill.paint.clone(), out)
    }
    fn shape(&mut self, coverage: &[CoverageRef], stage: usize, entries: &[PaintEntry], out: &mut Vec<Record>) -> Result<(), &'static str> {
        let entries: Vec<&PaintEntry> = entries.iter().filter(|entry| !matches!(entry, PaintEntry::Stroke(stroke) if stroke.width <= 0.)).collect();
        if entries.is_empty() { return Ok(()); }
        let mut letters = coverage.iter().map(|part| match part {
            CoverageRef::Instance(index) => self.letter(*index, stage),
            CoverageRef::Image(_) => Err(PICTURE),
        }).collect::<Result<Vec<_>, _>>()?;
        letters.retain(|letter| !letter.curves.is_empty());
        let after = self.after(stage);
        let strokes = || entries.iter().filter_map(|entry| if let PaintEntry::Stroke(stroke) = entry { Some(stroke) } else { None });
        let edges = strokes().next().map(|_| edges(&letters));
        let reach = strokes().map(Stroke::reach).fold(0., f64::max);
        let apart = edges.as_ref().is_none_or(|edges| edges.joined.is_empty() && edges.alone.iter().all(|(_, clear)| *clear)) && !crowded(&mut letters.iter().map(|letter| letter.room).collect::<Vec<_>>(), reach);
        let silhouette = if stage == 0 { self.silhouette } else { around(letters.iter().flat_map(|letter| corners(letter.room))) };
        let paint = |paint: &Paint| placed_paint(paint, after, silhouette);
        let placed = entries.iter().map(|entry| match entry {
            PaintEntry::Fill(fill) => Ok(PaintEntry::Fill(Fill { paint: paint(&fill.paint)?, unknown: None })),
            PaintEntry::Stroke(stroke) => Ok(PaintEntry::Stroke(Stroke { paint: paint(&stroke.paint)?, unknown: None, ..stroke.clone() })),
            PaintEntry::Opaque(_) => Err(UNKNOWN_PAINT),
        }).collect::<Result<Vec<_>, _>>()?;
        let even = after.and_then(even_scale);
        let live = |stroke: Stroke, scale: f64| PaintEntry::Stroke(Stroke { width: stroke.width * scale, ..stroke });
        let Some(edges) = edges else { return self.letters_path(&letters, apart, stage, Style::new(placed), out) };
        if let Some(scale) = even.filter(|_| apart) {
            let style = placed.into_iter().map(|entry| if let PaintEntry::Stroke(stroke) = entry { live(stroke, scale) } else { entry }).collect();
            return self.letters_path(&letters, apart, stage, Style::new(style), out);
        }
        let tolerance = OFF_BY / self.stretch(stage, around(letters.iter().flat_map(|letter| corners(letter.room))));
        for entry in placed {
            let PaintEntry::Stroke(stroke) = entry else { self.letters_path(&letters, false, stage, Style::new(vec![entry]), out)?; continue };
            let curves = |letter: &Letter| letter.curves.iter().map(|contour| subpath(contour)).collect::<Vec<_>>();
            let (style, mut parts, around_joined) = if let Some(scale) = even {
                let parts = edges.alone.iter().map(|&(letter, clear)| if clear { curves(letter) } else { self.placed_rings(&whole(letter), stage) }).collect::<Vec<_>>();
                (live(stroke, scale), parts, self.placed_rings(&edges.joined, stage))
            } else {
                let mut known = Strokes::new();
                let parts = edges.alone.iter().map(|(letter, _)| self.placed_rings(&self.stroked(letter, stage, &stroke, tolerance, &mut known), stage)).collect();
                let joined = self.placed_rings(&outlined(&edges.joined, &stroke, tolerance), stage);
                (PaintEntry::Fill(Fill { paint: stroke.paint, unknown: None }), parts, joined)
            };
            parts.push(around_joined);
            let style = Style::new(vec![style]);
            if !solid(&style) { parts = vec![parts.into_iter().flatten().collect()]; }
            for part in parts.into_iter().rev() { self.path(part, FillRule::NonZero, style.clone(), out)?; }
        }
        Ok(())
    }
    fn draws(&mut self, draws: &[ResultDraw], out: &mut Vec<Record>) -> Result<(), &'static str> {
        for draw in draws {
            match draw {
                ResultDraw::Shape { coverage, paints } => self.shape(coverage, 0, &paints.entries, out)?,
                ResultDraw::Image { .. } => return Err(PICTURE),
                ResultDraw::Group { opacity, children } if *opacity >= 1. => self.draws(children, out)?,
                ResultDraw::Group { opacity, children } => {
                    let mut inside = Vec::new();
                    self.draws(children, &mut inside)?;
                    if inside.is_empty() { continue; }
                    let id = ItemId(self.next);
                    self.next = self.next.checked_add(1).ok_or("No vector item identities remain")?;
                    out.push(Record::End);
                    out.extend(inside);
                    out.push(Record::Group(GroupItem { opacity: *opacity, ..GroupItem::new(id) }));
                }
            }
        }
        Ok(())
    }
}

fn drawn(text: &TextItem) -> Option<&TextPlayback> {
    match text.state() {
        TextState::Editable { result, .. } => result.as_ref().map(|result| &result.playback),
        TextState::Settled { playback } => playback.as_deref(),
    }
}
fn only_curves(draws: &[ResultDraw]) -> bool {
    draws.iter().all(|draw| match draw {
        ResultDraw::Shape { coverage, paints } => coverage.iter().all(|part| matches!(part, CoverageRef::Instance(_))) && !paints.entries.iter().any(|entry| matches!(entry, PaintEntry::Opaque(_))),
        ResultDraw::Image { .. } => false,
        ResultDraw::Group { children, .. } => only_curves(children),
    })
}

impl VectorObject {
    pub fn text_is_curves(&self, id: ItemId) -> bool {
        self.text_item(id).and_then(drawn).is_some_and(|playback| playback.mode() != ResultMode::SourcePixels && !playback.ink.is_empty() && only_curves(&playback.ink))
    }

    pub fn text_letters(&self, id: ItemId) -> usize { self.text_item(id).and_then(drawn).map_or(0, |playback| playback.silhouette.len()) }

    pub fn text_to_paths(&self, id: ItemId) -> Result<(Self, Vec<ItemId>), &'static str> {
        let text = self.text_item(id).ok_or("Item is not a text")?;
        let playback = drawn(text).ok_or("The words have no layout")?;
        if playback.mode() == ResultMode::SourcePixels { return Err(PICTURE); }
        let mut baked = LetterPaths { playback, maps: text.maps(), placement: text.placement, silhouette: [0.; 4], next: self.next_item() };
        let letters = playback.silhouette.iter().filter_map(|part| if let CoverageRef::Instance(index) = part { Some(baked.letter(*index, 0)) } else { None }).collect::<Result<Vec<_>, _>>()?;
        baked.silhouette = around(letters.iter().flat_map(|letter| corners(letter.room)));
        let (mut out, mut stage) = (Vec::new(), 0);
        match text.steps.as_deref() {
            None => baked.draws(&playback.ink, &mut out)?,
            Some(steps) => for entry in &steps.entries {
                match entry {
                    StepEntry::Map { op, .. } => stage += usize::from(PlaneMap::new(op).is_some()),
                    StepEntry::Contents { .. } => baked.draws(&playback.ink, &mut out)?,
                    StepEntry::Paint(entry) => baked.shape(&playback.silhouette, stage, std::slice::from_ref(entry), &mut out)?,
                }
            },
        }
        out.reverse();
        if out.is_empty() { return Err("The words have nothing to draw"); }
        for record in &mut out {
            match record {
                Record::Path(path) => (path.hidden, path.locked) = (text.hidden, text.locked),
                Record::Group(group) => (group.hidden, group.locked) = (text.hidden, text.locked),
                _ => (),
            }
        }
        let mut depth = 0;
        let tops = out.iter().filter_map(|record| match record {
            Record::Group(group) => { depth += 1; (depth == 1).then_some(group.id) }
            Record::End => { depth -= 1; None }
            record => record.id().filter(|_| depth == 0),
        }).collect();
        let next = baked.next;
        Ok((self.with_records_for(id, out, next)?, tops))
    }
}

#[cfg(test)]
#[path = "letter_paths_tests.rs"]
mod tests;
