use super::*;
use crate::PointerKind;

pub use contact_gestures::{EDGE_GRAB_CATCH_UP_MS, EDGE_GRAB_DISTANCE};
use contact_gestures::{EDGE_REACH, SCROLLING_EDGE_REACH};
const STRIP_EDGE_REACH: f32 = WORKSPACE_SPACING;

pub type EdgeGrab = contact_gestures::EdgeGrab<EdgeTarget>;
pub type EdgeGrabProgress = contact_gestures::EdgeGrabProgress<EdgeTarget>;
pub type EdgeMotion = contact_gestures::EdgeMotion<EdgeTarget>;
type Reach = contact_gestures::EdgeReach<EdgeTarget>;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum EdgeTarget {
    Divider { id: u32, axis: Axis },
    Floating { group: u32, edge: ResizeEdge },
    QuickMenu { edge: ResizeEdge },
}
impl contact_gestures::EdgeAxes for EdgeTarget {
    fn axes(self) -> [bool; 2] {
        match self {
            Self::Divider { axis, .. } => [axis == Axis::Horizontal, axis == Axis::Vertical],
            Self::Floating { edge: ResizeEdge::Left | ResizeEdge::Right, .. }
            | Self::QuickMenu { edge: ResizeEdge::Left | ResizeEdge::Right } => [true, false],
            Self::Floating { edge: ResizeEdge::Top | ResizeEdge::Bottom, .. }
            | Self::QuickMenu { edge: ResizeEdge::Top | ResizeEdge::Bottom } => [false, true],
            Self::Floating { .. } | Self::QuickMenu { .. } => [true, true],
        }
    }
}
impl EdgeTarget {
    pub fn cursor(self) -> &'static str {
        match self {
            Self::Divider { axis: Axis::Horizontal, .. } => "col-resize",
            Self::Divider { .. } => "row-resize",
            Self::Floating { edge, .. } | Self::QuickMenu { edge } => edge.cursor(),
        }
    }
}

pub(crate) fn edge_workspace_revision(workspace: Option<&str>, layout_generation: u64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    (workspace, layout_generation).hash(&mut hash);
    hash.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EdgeContact {
    Free,
    Pickup,
    Input,
}

fn tab_strip(g: &GroupPlacement) -> Option<Bounds> {
    g.tabs_visible.then_some(Bounds { height: TAB_BAR_HEIGHT.min(g.bounds.height), ..g.bounds })
}

impl ResolvedLayout {
    pub fn edge_grab_at(&self, point: [f32; 2], kind: PointerKind, contact: EdgeContact, finger_drawing: bool) -> Option<EdgeGrab> {
        let [x, y] = point;
        let grip = |g: &GroupPlacement| {
            let body = g.body();
            g.footer_grip.is_some_and(|grip| grip.contains(x - g.bounds.x, y - g.bounds.y))
                || g.tiles.as_ref().and_then(|t| t.grip).is_some_and(|grip| grip.contains(x - body.x, y - body.y))
        };
        if contact == EdgeContact::Input
            || self.groups.iter().any(grip)
            || self.collapsed.iter().any(|c| c.grip.contains(x, y))
        {
            return None;
        }
        let floating = self.groups.iter().rev().find(|g| g.floating && g.bounds.contains(x, y));
        let on_canvas = floating.is_none() && self.work_area.contains(x, y);
        let (edges, corner) = match floating {
            Some(floating) => self.floating_inside(floating, point, contact),
            None if on_canvas && kind != PointerKind::Touch => return None,
            None => {
                let tabs = self.groups.iter().find(|g| !g.floating && tab_strip(g).is_some_and(|b| b.contains(x, y)));
                let docked = self.divider_edges(point, kind, contact, tabs);
                if on_canvas && finger_drawing {
                    return EdgeGrab::new(point, [docked[0], None], None).map(|grab| EdgeGrab { must_cross: true, ..grab });
                }
                let (outside, corner) = if on_canvas { self.floating_outside(point) } else { ([None; 2], None) };
                ([0, 1].map(|i| Reach::nearer(docked[i], outside[i])), corner.filter(|_| contact == EdgeContact::Free))
            }
        };
        EdgeGrab::new(point, edges, corner)
    }

    pub fn edge_reset_at(&self, point: [f32; 2], kind: PointerKind, contact: EdgeContact, finger_drawing: bool) -> Option<u32> {
        if contact != EdgeContact::Free { return None; }
        match self.edge_grab_at(point, kind, contact, finger_drawing).filter(|grab| !grab.must_cross)?.edges[0]?.target {
            EdgeTarget::Divider { id, .. } => self.dividers.iter().any(|d| d.id == id && d.owner_side.is_some()).then_some(id),
            EdgeTarget::Floating { .. } | EdgeTarget::QuickMenu { .. } => None,
        }
    }

    fn side_reach(&self, d: &Divider, side: Edge, [x, y]: [f32; 2], kind: PointerKind) -> f32 {
        if self.work_area.contains(x, y) {
            if kind == PointerKind::Touch { EDGE_REACH } else { 0. }
        } else if d.owner_side.is_some_and(|owner| owner != side) {
            0.
        } else if d.axis == Axis::Horizontal {
            EDGE_REACH
        } else if self.groups.iter().any(|g| !g.floating && tab_strip(g).is_some_and(|b| b.contains(x, y))) {
            STRIP_EDGE_REACH
        } else if self.groups.iter().find(|g| !g.floating && g.bounds.contains(x, y)).is_some_and(|g| !g.scrolls) {
            EDGE_REACH
        } else {
            SCROLLING_EDGE_REACH
        }
    }

    fn divider_edges(&self, point: [f32; 2], kind: PointerKind, contact: EdgeContact, tabs: Option<&GroupPlacement>) -> [Option<Reach>; 2] {
        let mut edges = [None; 2];
        for d in self.dividers.iter().filter(|d| !d.fixed) {
            let along = usize::from(d.axis == Axis::Vertical);
            let [start, extent, cross, length] = if along == 0 {
                [d.bounds.x, d.bounds.width, d.bounds.y, d.bounds.height]
            } else {
                [d.bounds.y, d.bounds.height, d.bounds.x, d.bounds.width]
            };
            if along == 0 && (contact != EdgeContact::Free || tabs.is_some())
                || along == 1 && tabs.is_some_and(|g| (g.bounds.y - start - extent).abs() >= 0.5 || point[0] >= g.bounds.x + g.bounds.width - TILE_SIZE)
            {
                continue;
            }
            let reach = |low: bool| {
                let side = match (along, low) {
                    (0, true) => Edge::Left,
                    (0, false) => Edge::Right,
                    (_, true) => Edge::Top,
                    _ => Edge::Bottom,
                };
                let mut probe = point;
                probe[along] = if low { start - 1. } else { start + extent + 1. };
                self.side_reach(d, side, probe, kind)
            };
            let target = EdgeTarget::Divider { id: d.id, axis: d.axis };
            edges[along] = Reach::nearer(edges[along], Reach::across(target, along, [start, extent], [cross, length], point, reach));
        }
        edges
    }

    fn floating_inside(&self, g: &GroupPlacement, point: [f32; 2], contact: EdgeContact) -> ([Option<Reach>; 2], Option<Reach>) {
        box_inside_reach(g.bounds, g.tabs_visible, g.scrolls, point, contact, |edge| EdgeTarget::Floating { group: g.id, edge })
    }

    fn floating_outside(&self, point: [f32; 2]) -> ([Option<Reach>; 2], Option<Reach>) {
        self.groups.iter().filter(|g| g.floating).fold(([None; 2], None), |(edges, corner), g| {
            let (found, found_corner) = box_outside_reach(g.bounds, g.tabs_visible, point, |edge| EdgeTarget::Floating { group: g.id, edge });
            ([0, 1].map(|i| Reach::nearer(edges[i], found[i])), Reach::nearer(corner, found_corner))
        })
    }
}

fn box_reach(
    [x, y]: [f32; 2],
    side: Option<(ResizeEdge, f32, f32)>,
    bottom: Option<f32>,
    contact: EdgeContact,
    target: impl Fn(ResizeEdge) -> EdgeTarget,
) -> ([Option<Reach>; 2], Option<Reach>) {
    let reach = |edge, line, distance| Reach { target: target(edge), line, distance };
    let below = bottom.map(|line| reach(ResizeEdge::Bottom, [x, line], (y - line).abs()));
    let beside = side.filter(|_| contact == EdgeContact::Free).map(|(edge, distance, line)| reach(edge, [line, y], distance));
    let corner = beside.zip(below).map(|(side, bottom)| {
        let edge = if side.target == target(ResizeEdge::Left) { ResizeEdge::BottomLeft } else { ResizeEdge::BottomRight };
        reach(edge, [side.line[0], bottom.line[1]], side.distance.min(bottom.distance))
    });
    if corner.is_some() { ([None; 2], corner) } else { ([beside, below], None) }
}

fn box_inside_reach(
    b: Bounds,
    has_tabs: bool,
    scrolls: bool,
    [x, y]: [f32; 2],
    contact: EdgeContact,
    target: impl Fn(ResizeEdge) -> EdgeTarget,
) -> ([Option<Reach>; 2], Option<Reach>) {
    if has_tabs && y < b.y + TAB_BAR_HEIGHT.min(b.height) {
        return ([None; 2], None);
    }
    let side = [(ResizeEdge::Left, x - b.x, b.x), (ResizeEdge::Right, b.x + b.width - x, b.x + b.width)]
        .into_iter()
        .filter(|(_, distance, _)| *distance <= EDGE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1));
    let bottom = (b.y + b.height - y <= contact_gestures::inward_edge_reach(scrolls)).then_some(b.y + b.height);
    box_reach([x, y], side.map(|(edge, distance, line)| (edge, distance.max(0.), line)), bottom, contact, target)
}

fn box_outside_reach(
    b: Bounds,
    has_tabs: bool,
    [x, y]: [f32; 2],
    target: impl Fn(ResizeEdge) -> EdgeTarget,
) -> ([Option<Reach>; 2], Option<Reach>) {
    let top = b.y + if has_tabs { TAB_BAR_HEIGHT.min(b.height) } else { 0.0 };
    let side = [(ResizeEdge::Left, b.x - x, b.x), (ResizeEdge::Right, x - b.x - b.width, b.x + b.width)]
        .into_iter()
        .find(|(_, distance, _)| (0.0..=EDGE_REACH).contains(distance) && (top..=b.y + b.height + EDGE_REACH).contains(&y));
    let below = y - b.y - b.height;
    let bottom = ((0.0..=EDGE_REACH).contains(&below) && (b.x - EDGE_REACH..=b.x + b.width + EDGE_REACH).contains(&x))
        .then_some(b.y + b.height);
    box_reach([x, y], side, bottom, EdgeContact::Free, target)
}

pub fn quick_menu_edge_grab_at(
    bounds: Bounds,
    has_tabs: bool,
    scrolls: bool,
    point: [f32; 2],
    kind: PointerKind,
    contact: EdgeContact,
    finger_drawing: bool,
) -> Option<EdgeGrab> {
    if contact == EdgeContact::Input {
        return None;
    }
    let target = |edge| EdgeTarget::QuickMenu { edge };
    let (edges, corner) = if bounds.contains(point[0], point[1]) {
        box_inside_reach(bounds, has_tabs, scrolls, point, contact, target)
    } else if kind == PointerKind::Touch && !finger_drawing {
        box_outside_reach(bounds, has_tabs, point, target)
    } else {
        return None;
    };
    EdgeGrab::new(point, edges, corner)
}

#[cfg(test)]
#[path = "edge_grab_tests.rs"]
mod tests;
