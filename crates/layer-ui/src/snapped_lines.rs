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

struct Place { tapped: Point, aimed: Option<Point>, point: Point, corner: Option<(EdgeStrip, f32)>, piece: Piece }

#[derive(Clone, Copy, PartialEq)]
struct Aim { from: Point, to: Point, distance: f32 }
#[derive(Default)]
struct Hover { trace: Option<(Aim, EdgeTrace)>, shown: Option<(Aim, Vec<Point>)> }
impl Hover {
    fn is_empty(&self) -> bool { self.trace.is_none() && self.shown.is_none() }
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

const OUTLINE_MAP_REUSE_RATIO: f32 = 1.5;

fn outline_map_fresh_cell(region: [u32; 4]) -> [f32; 2] {
    let [_, _, rw, rh] = region;
    let [mw, mh] = layer_render::small_shape(rw, rh, layer_render::OUTLINE_MAP_SIDE);
    [rw as f32 / mw as f32, rh as f32 / mh as f32]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OutlineMapKey {
    owner: u64,
    revision: u64,
    working: u64,
    source_mode: RegionSource,
    region: Option<[u32; 4]>,
    distance: u32,
    paused: bool,
    has_map: bool,
}

type HoverCheckKey = (u64, u64, u64, RegionSource);

fn outline_map_usable(
    map: &layer_render::OutlineMap,
    source: &layer_render::RegionSource,
    region: [u32; 4],
    doc_distance: f32,
) -> bool {
    let fresh = outline_map_fresh_cell(region);
    let cell = map.map.cell_size();
    map.source.same_content(source)
        && map.map.covers_region(region)
        && cell[0] <= fresh[0] * OUTLINE_MAP_REUSE_RATIO
        && cell[1] <= fresh[1] * OUTLINE_MAP_REUSE_RATIO
        && map.map.fits_distance(doc_distance)
}

pub(super) struct SnappedLine {
    id: u64,
    extent: [u32; 2],
    pub(super) map: Option<layer_render::OutlineMap>,
    places: Vec<Place>,
    followed: usize,
    hover: Hover,
    hover_source: Option<layer_render::RegionSource>,
    hover_checked: Option<HoverCheckKey>,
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
        self.places.push(Place { tapped: point, aimed, point, corner: distance.map(|distance| (corner_strip(point, distance), distance)), piece });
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
        if let Some(found) = self.places.iter().enumerate().find_map(|(index, place)| place.corner.as_ref().map(|(strip, _)| (Part::Corner(index), strip.clone()))) {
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
    fn answer(&mut self, part: Part, strip: &EdgeStrip, source: &layer_render::RegionSource, colors: &[[f32; 4]]) {
        if let Some(map) = &mut self.map {
            if map.source.same_content(source) { map.source = source.clone(); }
            else { self.map = None; self.hover = Hover::default(); self.hover_source = None; if matches!(part, Part::Hover) { return; } }
        }
        let map = self.map.as_ref().map(|map| map.map.as_ref());
        match part {
            Part::Corner(index) => {
                if let Some(place) = self.places.get_mut(index).filter(|place| place.corner.as_ref().is_some_and(|(s, _)| s == strip)) {
                    let distance = place.corner.take().unwrap().1;
                    place.point = snapped_corner(strip, colors, self.extent, distance, map);
                    for next in index + 1..self.places.len() {
                        let Some(aimed) = self.places[next].aimed else { break; };
                        self.places[next].point = at_fixed_angle(self.places[next - 1].point, aimed);
                    }
                }
            }
            Part::Piece(index) => {
                let piece = if index == self.places.len() { Some(&mut self.closing) } else { self.places.get_mut(index).map(|place| &mut place.piece) };
                if let Some(Piece::Traced(trace)) = piece { trace.solve(strip, colors, map); }
            }
            Part::Hover => {
                if self.hover_source.as_ref().is_some_and(|old| !old.same_content(source)) {
                    self.hover = Hover::default();
                    self.hover_source = None;
                    return;
                }
                if let Some((_, trace)) = &mut self.hover.trace { trace.solve(strip, colors, map); }
                self.hover.show();
                self.hover_source = Some(source.clone());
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
        self.hover_source = None;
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
pub(super) struct SnappedLines { lines: VecDeque<SnappedLine>, made: u64, stirred: bool, strip_source: Option<(HoverCheckKey, layer_render::RegionSource)> }
impl SnappedLines {
    fn begin(&mut self, extent: [u32; 2], map: Option<layer_render::OutlineMap>) -> &mut SnappedLine {
        self.drop_open();
        self.made += 1;
        self.stirred = true;
        self.lines.push_back(SnappedLine {
            id: self.made, extent, map, places: Vec::new(), followed: 0, hover: Hover::default(), hover_source: None, hover_checked: None, closing: Piece::Straight, ended: None, plain: false, landing: None,
        });
        self.lines.back_mut().unwrap()
    }
    pub fn begin_hand(&mut self, start: Point, distance: f32, extent: [u32; 2], map: Option<layer_render::OutlineMap>) {
        self.begin(extent, map).places.push(Place { tapped: start, aimed: None, point: start, corner: None, piece: Piece::Traced(EdgeTrace::hand(distance, extent)) });
    }
    pub fn add_point(&mut self, path: &[Point], point: Point, distance: Option<f32>, aimed: Option<Point>, extent: [u32; 2], map: Option<layer_render::OutlineMap>) {
        if self.open().is_none() {
            if distance.is_none() { return; }
            let line = self.begin(extent, map);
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
            line.hover_source = None;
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
            let line = self.begin([0, 0], None);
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
    pub fn answer(&mut self, ask: &EdgeAsk, source: &layer_render::RegionSource, colors: &[[f32; 4]]) {
        self.stirred = true;
        if let Some(line) = self.lines.iter_mut().find(|line| line.id == ask.line) { line.answer(ask.part, &ask.strip, source, colors); }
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
    fn visible_document_region(&self) -> Option<[u32; 4]> {
        let extent = self.engine.document().composition().size;
        let viewport = self.state.camera.viewport;
        if extent.contains(&0) || viewport.contains(&0) { return None; }
        let [vw, vh] = viewport.map(f64::from);
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for corner in [[0., 0.], [vw, 0.], [0., vh], [vw, vh]] {
            let p = self.state.camera.surface_to_document64(corner);
            for axis in 0..2 {
                low[axis] = low[axis].min(p[axis]);
                high[axis] = high[axis].max(p[axis]);
            }
        }
        if (0..2).any(|i| !low[i].is_finite() || !high[i].is_finite() || high[i] <= 0. || low[i] >= f64::from(extent[i])) {
            return None;
        }
        let low = [0, 1].map(|i| low[i].clamp(0., f64::from(extent[i])).floor() as u32);
        let high = [0, 1].map(|i| high[i].clamp(0., f64::from(extent[i])).ceil() as u32);
        let size = [high[0].saturating_sub(low[0]), high[1].saturating_sub(low[1])];
        (!size.contains(&0)).then_some([low[0], low[1], size[0], size[1]])
    }
    fn view_moving(&self) -> bool {
        self.animating_view()
            || self.interaction.axes.active()
            || self.interaction.pointer.is_some_and(|p| p.navigation.is_some())
            || self.touch.is_active()
            || self.navigator_drag.is_some()
            || self.workspace_interaction_active()
            || self.workspace_transition
    }
    fn lasso_pen_down(&self) -> bool {
        self.selection_tools.contact || !self.navigation_idle() || self.paint_contact_busy()
    }
    fn outline_map_source(&self) -> Option<layer_render::RegionSource> {
        (!self.engine.document().has_animated_effects()).then(|| self.snap_reading_source()).flatten()
    }
    pub(super) fn lasso_outline_map(&self, doc_distance: f32) -> Option<layer_render::OutlineMap> {
        let (owner, _, map) = self.region_tools.outline_map.as_ref()?;
        if *owner != self.engine.document().owner { return None; }
        let source = self.outline_map_source()?;
        let region = self.visible_document_region()?;
        outline_map_usable(map, &source, region, doc_distance).then(|| map.clone())
    }
    pub(super) fn lasso_down_outline_map(&self) -> Option<layer_render::OutlineMap> {
        if let Some(replayed) = &self.region_tools.replayed_outline_map {
            return replayed.clone();
        }
        self.lasso_snap_distance().and_then(|d| self.lasso_outline_map(d))
    }
    fn outline_map_wish(&self, source: Option<layer_render::RegionSource>, region: Option<[u32; 4]>, doc_distance: f32, paused: bool) -> Option<layer_render::OutlineMapWish> {
        let region = region?;
        let fresh = outline_map_fresh_cell(region);
        if fresh[0] > doc_distance || fresh[1] > doc_distance { return None; }
        let source = source?;
        if self.region_tools.outline_map.as_ref().is_some_and(|(owner, _, map)| *owner == self.engine.document().owner && outline_map_usable(map, &source, region, doc_distance)) {
            return None;
        }
        Some(layer_render::OutlineMapWish { source, region, paused })
    }
    pub(super) fn sync_outline_map(&mut self) {
        let doc = self.engine.document();
        let (owner, revision, working) = (doc.owner, doc.revision, doc.working.generation);
        let distance = self.lasso_snap_distance();
        if self.region_tools.outline_map.as_ref().is_some_and(|(id, rev, _)| *id != owner || (distance.is_none() && *rev != revision)) {
            self.region_tools.outline_map = None;
        }
        let Some(distance) = distance.filter(|_| !self.view_moving()) else {
            if self.region_tools.outline_map_key.take().is_some() { self.engine.backend_mut().prepare_outline_map(None); }
            return;
        };
        let (region, paused) = (self.visible_document_region(), self.lasso_pen_down());
        let key = OutlineMapKey {
            owner, revision, working, source_mode: self.region_tools.source[0], region,
            distance: distance.to_bits(), paused, has_map: self.region_tools.outline_map.is_some(),
        };
        if self.region_tools.outline_map_key == Some(key) { return; }
        let source = self.outline_map_source();
        if let Some((_, rev, map)) = &mut self.region_tools.outline_map {
            if let Some(current) = &source && *rev != revision && map.source.same_content(current) {
                *rev = revision;
                map.source = current.clone();
            } else if source.is_none() || *rev != revision {
                self.region_tools.outline_map = None;
            }
        }
        self.region_tools.outline_map_key = Some(OutlineMapKey { has_map: self.region_tools.outline_map.is_some(), ..key });
        let wish = self.outline_map_wish(source, region, distance, paused);
        if wish.is_some() { self.ensure_selection_model_requested(); }
        self.engine.backend_mut().prepare_outline_map(wish.as_ref());
    }
    pub(super) fn poll_outline_map(&mut self) {
        if let Some(arrived) = self.engine.backend_mut().take_outline_map()
            && let Some(doc_distance) = self.lasso_snap_distance()
            && !self.view_moving()
            && let Some(region) = self.visible_document_region()
            && let Some(source) = self.outline_map_source()
            && outline_map_usable(&arrived, &source, region, doc_distance)
        {
            let doc = self.engine.document();
            self.region_tools.outline_map = Some((doc.owner, doc.revision, layer_render::OutlineMap { source, map: arrived.map }));
            self.region_tools.outline_map_key = None;
        }
        self.sync_outline_map();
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
    pub(super) fn answer_edge_ask(&mut self, ask: &EdgeAsk, source: &layer_render::RegionSource, colors: &[[f32; 4]]) {
        self.region_tools.lines.answer(ask, source, colors);
        self.place_snapped_points();
        self.layer_interaction.changed = true;
    }
    fn cached_strip_source(&mut self) -> Option<layer_render::RegionSource> {
        let doc = self.engine.document();
        let key = (doc.owner, doc.revision, doc.working.generation, self.region_tools.source[0]);
        if let Some((cached, source)) = &self.region_tools.lines.strip_source && *cached == key { return Some(source.clone()); }
        let source = self.snap_reading_source();
        self.region_tools.lines.strip_source = source.as_ref().map(|src| (key, src.clone()));
        source
    }
    pub(super) fn advance_snapped_lines(&mut self) -> Result<u32, String> {
        let owner = self.engine.document().owner;
        self.region_tools.lines.lines.retain(|line| line.ended.is_none_or(|ended| ended.owner == owner));
        if self.region_tools.lines.lines.is_empty() { self.region_tools.lines.strip_source = None; }
        if let Some(line) = self.region_tools.lines.open().filter(|line| !line.follows_hand() && (!line.hover.is_empty() || line.map.is_some())) {
            let doc = self.engine.document();
            let key = (doc.owner, doc.revision, doc.working.generation, self.region_tools.source[0]);
            if line.hover_checked != Some(key) {
                let current = self.cached_strip_source();
                let line = self.region_tools.lines.open_mut().unwrap();
                line.hover_checked = Some(key);
                let map_stale = line.map.as_ref().is_some_and(|map| current.as_ref().is_none_or(|src| !map.source.same_content(src)));
                let hover_stale = line.hover_source.as_ref().is_some_and(|old| current.as_ref().is_none_or(|src| !old.same_content(src)));
                if map_stale { line.map = None; }
                else if let (Some(map), Some(src)) = (&mut line.map, &current) { map.source = src.clone(); }
                if map_stale || hover_stale { line.hover = Hover::default(); line.hover_source = None; self.region_tools.lines.stir(); }
                else if let (Some(hover_src), Some(src)) = (&mut line.hover_source, &current) { *hover_src = src.clone(); }
            }
        }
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
            let Some(source) = self.cached_strip_source() else {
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
