use super::*;
use layer_core::{Point, Symmetry};
use crate::session::selection_tools::at_fixed_angle;
use layer_engine::{EdgeTrace, corner_strip, snapped_corner};
use layer_render::EdgeStrip;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EdgeSnapOptions {
    pub snap: bool,
    pub distance: f32,
}
impl Default for EdgeSnapOptions {
    fn default() -> Self { Self { snap: false, distance: 16. } }
}
impl EdgeSnapOptions {
    pub(super) fn is_default(&self) -> bool { *self == Self::default() }
    pub(super) fn distance_control() -> NumericControl { NumericControl::whole_pixels(4., 64.) }
}

#[derive(Clone, Debug)]
pub(super) struct EdgeAsk { line: u64, part: Part, pub(super) strip: EdgeStrip }
#[derive(Clone, Copy, Debug)]
enum Part { Corner(usize), Piece(usize), Hover }

enum Piece { Straight, Unsolved { distance: f32, shown: Vec<Point> }, Traced(EdgeTrace) }
impl Piece {
    fn trace(&mut self, from: Point, to: Point, extent: [u32; 2]) -> Option<&mut EdgeTrace> {
        if let Self::Unsolved { distance, shown } = self {
            *self = Self::Traced(EdgeTrace::side(from, to, *distance, extent, std::mem::take(shown)));
        }
        if let Self::Traced(trace) = self { Some(trace) } else { None }
    }
    fn strip(&mut self, from: Point, to: Point, extent: [u32; 2]) -> Option<EdgeStrip> { self.trace(from, to, extent)?.strip() }
    fn is_settled(&self) -> bool {
        match self { Self::Straight => true, Self::Unsolved { .. } => false, Self::Traced(trace) => trace.is_settled() }
    }
    fn give_up(&mut self) {
        match self { Self::Traced(trace) => trace.give_up(), _ => *self = Self::Straight }
    }
    fn draw(&self, to: Point, line: &mut Vec<Point>) {
        match self {
            Self::Straight => line.push(to),
            Self::Unsolved { shown, .. } => { line.extend(shown); line.push(to); }
            Self::Traced(trace) => line.extend(trace.points()),
        }
    }
}

struct Place { tapped: Point, aimed: Option<Point>, point: Point, corner: Option<EdgeStrip>, piece: Piece }

#[derive(Clone, Copy, PartialEq)]
struct Aim { from: Point, to: Point, distance: f32 }
#[derive(Default)]
struct Hover { trace: Option<(Aim, EdgeTrace)>, shown: Option<(Aim, Vec<Point>)> }
impl Hover {
    fn strip(&mut self, aim: Aim, extent: [u32; 2]) -> Option<EdgeStrip> {
        if self.shown.as_ref().is_some_and(|(shown, _)| *shown == aim) { return None; }
        if self.trace.as_ref().is_none_or(|(traced, _)| *traced != aim) {
            self.trace = Some((aim, EdgeTrace::preview(aim.from, aim.to, aim.distance, extent)));
        }
        let strip = self.trace.as_ref()?.1.strip();
        self.show();
        strip
    }
    fn show(&mut self) {
        if let Some((aim, trace)) = self.trace.take_if(|(_, trace)| trace.is_settled()) { self.shown = Some((aim, trace.points())); }
    }
    fn shown(&self, wanted: Aim) -> Vec<Point> {
        self.shown.as_ref().filter(|(aim, _)| *aim == wanted).map(|(_, points)| points.clone()).unwrap_or_default()
    }
    fn towards(&self, wanted: Aim) -> Vec<Point> {
        let Some((_, points)) = self.shown.as_ref().filter(|(aim, _)| (aim.from, aim.distance) == (wanted.from, wanted.distance)) else { return Vec::new(); };
        let away = |point: &Point| (point.x - wanted.to.x).hypot(point.y - wanted.to.y);
        let closest = (0..points.len()).min_by(|&a, &b| away(&points[a]).total_cmp(&away(&points[b]))).filter(|&last| away(&points[last]) <= wanted.distance);
        closest.map_or_else(Vec::new, |last| points[..=last].to_vec())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Ended { pub owner: u64, pub mode: SelectionMode, pub feather: f32, pub symmetry: Option<Symmetry> }

pub(super) struct SnappedLine {
    id: u64,
    extent: [u32; 2],
    places: Vec<Place>,
    followed: usize,
    hover: Hover,
    closing: Piece,
    ended: Option<Ended>,
    plain: bool,
    landing: Option<u64>,
}
impl SnappedLine {
    fn add(&mut self, point: Point, distance: Option<f32>, aimed: Option<Point>) {
        let distance = distance.filter(|_| !self.plain);
        let piece = match (self.places.last(), distance) {
            (Some(last), Some(distance)) => Piece::Unsolved { distance, shown: self.hover.shown(Aim { from: last.point, to: point, distance }) },
            _ => Piece::Straight,
        };
        self.places.push(Place { tapped: point, aimed, point, corner: distance.map(|distance| corner_strip(point, distance)), piece });
    }
    fn follows_hand(&self) -> bool { matches!(self.places.first(), Some(Place { piece: Piece::Traced(_), .. })) }
    fn follow(&mut self, hand: &[Point]) {
        if let Some(Piece::Traced(trace)) = self.places.first_mut().map(|place| &mut place.piece) { trace.follow(hand); }
        self.followed = hand.len();
    }
    fn ends(&self) -> Option<(Point, Point)> {
        let line = self.outline(&[], None);
        Some((*line.first()?, *line.last()?))
    }
    fn next(&mut self, pointer: Option<(Point, f32)>) -> Option<(Part, EdgeStrip)> {
        if let Some(found) = self.places.iter().enumerate().find_map(|(index, place)| Some((Part::Corner(index), place.corner.clone()?))) {
            return Some(found);
        }
        for index in 0..self.places.len() {
            let from = self.places[index.saturating_sub(1)].point;
            let to = self.places[index].point;
            if let Some(strip) = self.places[index].piece.strip(from, to, self.extent) { return Some((Part::Piece(index), strip)); }
        }
        if self.ended.is_some() {
            if self.closing.is_settled() { return None; }
            let (first, last) = self.ends()?;
            return self.closing.strip(last, first, self.extent).map(|strip| (Part::Piece(self.places.len()), strip));
        }
        let (to, distance) = pointer.filter(|_| !self.plain)?;
        let from = self.places.last()?.point;
        self.hover.strip(Aim { from, to, distance }, self.extent).map(|strip| (Part::Hover, strip))
    }
    fn answer(&mut self, part: Part, strip: &EdgeStrip, colors: &[[f32; 4]]) {
        match part {
            Part::Corner(index) => {
                if let Some(place) = self.places.get_mut(index).filter(|place| place.corner.as_ref() == Some(strip)) {
                    place.point = snapped_corner(strip, colors, self.extent);
                    place.corner = None;
                    for next in index + 1..self.places.len() {
                        let Some(aimed) = self.places[next].aimed else { break; };
                        self.places[next].point = at_fixed_angle(self.places[next - 1].point, aimed);
                    }
                }
            }
            Part::Piece(index) => {
                let piece = if index == self.places.len() { Some(&mut self.closing) } else { self.places.get_mut(index).map(|place| &mut place.piece) };
                if let Some(Piece::Traced(trace)) = piece { trace.solve(strip, colors); }
            }
            Part::Hover => {
                if let Some((_, trace)) = &mut self.hover.trace { trace.solve(strip, colors); }
                self.hover.show();
            }
        }
    }
    fn end(&mut self, ended: Ended, closing: Option<f32>) {
        if let Some(Piece::Traced(trace)) = self.places.first_mut().map(|place| &mut place.piece) && trace.is_open() { trace.lift(); }
        self.closing = match (closing.filter(|_| !self.plain), self.ends()) {
            (Some(distance), Some((first, last))) => Piece::Unsolved { distance, shown: self.hover.shown(Aim { from: last, to: first, distance }) },
            _ => Piece::Straight,
        };
        self.ended = Some(ended);
    }
    fn give_up(&mut self) {
        self.plain = true;
        for place in &mut self.places {
            place.corner = None;
            place.piece.give_up();
        }
        self.closing.give_up();
        self.hover = Hover::default();
    }
    fn is_finished(&self) -> bool {
        self.ended.is_some() && self.closing.is_settled() && self.places.iter().all(|place| place.corner.is_none() && place.piece.is_settled())
    }
    pub(super) fn outline(&self, tail: &[Point], snapped: Option<f32>) -> Vec<Point> {
        let mut line = Vec::new();
        for place in &self.places { place.piece.draw(place.point, &mut line); }
        let first = line.first().copied();
        if self.ended.is_some() {
            if let Some(first) = first { self.closing.draw(first, &mut line); }
        } else if let (Some(distance), Some(last), Some(&to)) = (snapped, self.places.last(), tail.last()) {
            line.extend(self.hover.towards(Aim { from: last.point, to, distance }));
        }
        line.extend(tail);
        line.dedup();
        if self.ended.is_some() { line.pop_if(|last| Some(*last) == first); }
        line
    }
}

#[derive(Default)]
pub(super) struct SnappedLines { lines: VecDeque<SnappedLine>, made: u64, stirred: bool }
impl SnappedLines {
    fn begin(&mut self, extent: [u32; 2]) -> &mut SnappedLine {
        self.drop_open();
        self.made += 1;
        self.stirred = true;
        self.lines.push_back(SnappedLine {
            id: self.made, extent, places: Vec::new(), followed: 0, hover: Hover::default(), closing: Piece::Straight, ended: None, plain: false, landing: None,
        });
        self.lines.back_mut().unwrap()
    }
    pub fn begin_hand(&mut self, start: Point, distance: f32, extent: [u32; 2]) {
        self.begin(extent).places.push(Place { tapped: start, aimed: None, point: start, corner: None, piece: Piece::Traced(EdgeTrace::hand(distance, extent)) });
    }
    pub fn add_point(&mut self, path: &[Point], point: Point, distance: Option<f32>, aimed: Option<Point>, extent: [u32; 2]) {
        if self.open().is_none() {
            if distance.is_none() { return; }
            let line = self.begin(extent);
            for &before in path { line.add(before, None, None); }
        }
        self.stirred = true;
        self.open_mut().unwrap().add(point, distance, aimed);
    }
    pub fn remove_point(&mut self) {
        self.stirred = true;
        if let Some(line) = self.open_mut() {
            line.places.pop();
            line.hover = Hover::default();
            if line.places.is_empty() { self.lines.pop_back(); }
        }
    }
    pub fn open(&self) -> Option<&SnappedLine> { self.lines.back().filter(|line| line.ended.is_none()) }
    fn open_mut(&mut self) -> Option<&mut SnappedLine> { self.lines.back_mut().filter(|line| line.ended.is_none()) }
    pub fn take_open(&mut self) -> Option<SnappedLine> { self.lines.pop_back_if(|line| line.ended.is_none()) }
    pub fn drop_open(&mut self) { self.take_open(); }
    pub fn closed(&self) -> usize { self.lines.iter().filter(|line| line.ended.is_some()).count() }
    pub fn waiting(&self) -> bool { self.closed() > 0 }
    pub fn stir(&mut self) { self.stirred = !self.lines.is_empty(); }
    pub fn ask_again(&mut self) {
        if let Some(line) = self.lines.front_mut() { line.landing = None; }
        self.stir();
    }
    pub fn stirred(&self) -> bool { self.stirred }
    pub fn tapped(&self, index: usize) -> Option<Point> { self.open()?.places.get(index).map(|place| place.tapped) }
    pub fn end(&mut self, points: &[Point], ended: Ended, closing: Option<f32>) -> bool {
        if let Some(line) = self.open_mut() {
            line.end(ended, closing);
        } else if self.waiting() {
            let line = self.begin([0, 0]);
            for &point in points { line.add(point, None, None); }
            line.end(ended, None);
        } else {
            return false;
        }
        self.stirred = true;
        true
    }
    pub fn refused(&mut self, reading: bool) -> bool {
        if reading { self.give_up(); }
        !reading && self.lines.pop_front_if(|line| line.landing.is_some()).is_some()
    }
    pub fn give_up(&mut self) {
        self.lines.pop_back_if(|line| line.ended.is_none() && line.follows_hand());
        for line in &mut self.lines { line.give_up(); }
        self.stir();
    }
    fn next(&mut self, pointer: Option<(Point, f32)>) -> Option<EdgeAsk> {
        self.lines.iter_mut().find_map(|line| line.next(pointer).map(|(part, strip)| EdgeAsk { line: line.id, part, strip }))
    }
    pub fn answer(&mut self, ask: &EdgeAsk, colors: &[[f32; 4]]) {
        self.stirred = true;
        if let Some(line) = self.lines.iter_mut().find(|line| line.id == ask.line) { line.answer(ask.part, &ask.strip, colors); }
    }
    pub fn waiting_outlines(&self) -> impl Iterator<Item = (Vec<Point>, Option<Symmetry>)> {
        self.lines.iter().filter_map(|line| line.ended.map(|ended| (line.outline(&[], None), ended.symmetry)))
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn snap_selected(&self) -> bool {
        let options = &self.selection_tools.options;
        let lasso = self.layer_interaction.tool.selection_tool().and_then(|tool| options.edge_snap(tool));
        lasso.map_or(options.brush.snap, |lasso| lasso.snap) && self.snap_refusal().is_none()
    }
    pub(super) fn snap_offered(&self) -> bool {
        matches!(self.layer_interaction.tool.selection_tool(), Some(SelectionTool::Brush | SelectionTool::Lasso | SelectionTool::Polygon))
    }
    pub(super) fn snap_refusal_with(&self, tool: Option<SelectionTool>) -> Option<MessageId> {
        let straight = tool == Some(SelectionTool::Polygon) && self.selection_tools.options.constrain_angles;
        self.snap_refusal().or_else(|| straight.then_some(MessageId::COMMANDS_SELECTION_SNAP_ANGLES_CONSTRAINED))
    }
    pub(super) fn snap_active(&self) -> bool { self.snap_offered() && self.snap_selected() }
    pub(super) fn lasso_snap_distance(&self) -> Option<f32> {
        let tool = self.layer_interaction.tool.selection_tool()?;
        let options = self.selection_tools.options.edge_snap(tool)?;
        let straight = tool == SelectionTool::Polygon && self.constrains_angles();
        (!straight && self.snap_selected()).then_some(options.distance / self.document_scale())
    }
    pub(super) fn end_snapped_hand(&mut self, hand: &[Point]) -> bool {
        if self.layer_interaction.tool != LayerCanvasTool::Select { return false; }
        if let Some(line) = self.region_tools.lines.open_mut() { line.follow(hand); }
        self.region_tools.lines.end(hand, self.snapped_line_end(), self.lasso_snap_distance())
    }
    pub(super) fn snapped_line_end(&self) -> Ended {
        Ended {
            owner: self.engine.document().owner, mode: self.effective_selection_mode(),
            feather: self.selection_tools.options.feather, symmetry: self.layer_interaction.symmetry,
        }
    }
    pub(super) fn snapped_hand_outline(&self) -> Vec<Point> {
        let hand = &self.layer_interaction.path;
        match self.region_tools.lines.open() {
            Some(line) => line.outline(&hand[line.followed.min(hand.len())..], None),
            None => hand.clone(),
        }
    }
    pub(super) fn snapped_polygon_outline(&self) -> Option<Vec<Point>> {
        Some(self.region_tools.lines.open()?.outline(self.selection_tools.hover.as_slice(), self.lasso_snap_distance()))
    }
    pub(super) fn resume_snapped_line(&mut self, line: Option<SnappedLine>) {
        self.region_tools.lines.drop_open();
        self.region_tools.lines.lines.extend(line);
        self.region_tools.lines.stir();
        self.place_snapped_points();
    }
    fn place_snapped_points(&mut self) {
        if let Some(line) = self.region_tools.lines.open().filter(|line| !line.follows_hand()) {
            for (point, place) in self.layer_interaction.path.iter_mut().zip(&line.places) { *point = place.point; }
        }
    }
    pub(super) fn answer_edge_ask(&mut self, ask: &EdgeAsk, colors: &[[f32; 4]]) {
        self.region_tools.lines.answer(ask, colors);
        self.place_snapped_points();
        self.layer_interaction.changed = true;
    }
    pub(super) fn advance_snapped_lines(&mut self) -> Result<u32, String> {
        let owner = self.engine.document().owner;
        self.region_tools.lines.lines.retain(|line| line.ended.is_none_or(|ended| ended.owner == owner));
        let hand = &self.layer_interaction.path;
        if let Some(line) = self.region_tools.lines.open_mut().filter(|line| line.follows_hand() && line.followed != hand.len()) {
            line.follow(hand);
            self.region_tools.lines.stir();
        }
        let mut changed = 0;
        while self.region_tools.idle() && self.region_tools.lines.stirred() {
            if let Some(mut line) = self.region_tools.lines.lines.pop_front_if(|line| line.is_finished()) {
                changed |= regions::DOCUMENT | regions::COMMANDS;
                let revision = self.engine.document().revision;
                let committed = if line.landing.is_none() { self.commit_snapped_line(&line) } else { Ok(()) };
                if !self.region_tools.idle() {
                    line.landing = Some(revision);
                    self.region_tools.lines.lines.push_front(line);
                    self.region_tools.lines.stir();
                } else if line.landing.unwrap_or(revision) == self.engine.document().revision {
                    self.selection_stroke_left_nothing();
                }
                committed?;
                continue;
            }
            let pointer = self.selection_tools.hover.zip(self.lasso_snap_distance());
            let Some(ask) = self.region_tools.lines.next(pointer) else {
                self.region_tools.lines.stirred = self.region_tools.lines.lines.front().is_some_and(SnappedLine::is_finished);
                continue;
            };
            let Some(source) = self.snap_reading_source() else {
                if self.lines_from(self.region_tools.source[0]) == RegionSource::Reference { self.notify_missing_reference(); }
                self.region_tools.lines.give_up();
                continue;
            };
            self.queue_edge_ask(source, ask);
        }
        Ok(changed)
    }
    pub(super) fn withdraw_snapped_line(&mut self) -> bool {
        if !self.layer_interaction.path.is_empty() { return false; }
        let Some(line) = self.region_tools.lines.lines.pop_back_if(|line| line.ended.is_some()) else { return false; };
        if line.landing.is_some() || self.region_tools.reading_edges() { self.abandon_region(); }
        self.layer_interaction.changed = true;
        true
    }
    fn commit_snapped_line(&mut self, line: &SnappedLine) -> Result<(), String> {
        let points = line.outline(&[], None);
        let Some(Ended { mode, feather, symmetry, .. }) = line.ended else { return Ok(()); };
        let mode = self.selection_tools.gesture_mode.replace(mode);
        let symmetry = std::mem::replace(&mut self.layer_interaction.symmetry, symmetry);
        let feather = std::mem::replace(&mut self.selection_tools.options.feather, feather);
        let committed = self.commit_selection_points(points);
        self.selection_tools.options.feather = feather;
        self.selection_tools.gesture_mode = mode;
        self.layer_interaction.symmetry = symmetry;
        committed
    }
}
