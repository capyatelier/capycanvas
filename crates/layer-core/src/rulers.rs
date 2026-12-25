//! Document-space drawing guides. Snapping is geometry, never pixel rendering.
use crate::{DocumentError, Point, Rect, Symmetry, SymmetryMode};
use serde::{Deserialize, Serialize};

pub(crate) const MAX_RULERS: usize = 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RulerKind {
    #[default]
    Straight,
    Parallel,
    Radial,
    Symmetry,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RulerGeometry {
    Straight { start: Point, end: Point },
    Parallel { start: Point, end: Point },
    Radial { center: Point },
    Symmetry { center: Point, end: Point, mode: SymmetryMode, sections: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ruler {
    pub id: crate::authored::PortableId,
    pub geometry: RulerGeometry,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<crate::authored::PortableId>,
}

impl Ruler {
    pub fn new(id: crate::authored::PortableId, geometry: RulerGeometry) -> Self {
        Self { id, geometry, paused: false, layer: None }
    }
}

/// A stroke owns this snapshot, so moving/changing guides cannot bend old ink.
/// Only a radial stroke starting exactly at its center has no direction yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerConstraint {
    pub origin: Point,
    pub direction: Option<Point>,
}

fn sub(a: Point, b: Point) -> Point {
    Point { x: a.x - b.x, y: a.y - b.y }
}
fn unit(d: Point) -> Option<Point> {
    let length = d.x.hypot(d.y);
    (length.is_finite() && length >= 0.001).then(|| Point { x: d.x / length, y: d.y / length })
}
fn dot(a: Point, b: Point) -> f32 {
    a.x * b.x + a.y * b.y
}

impl RulerGeometry {
    pub fn kind(self) -> RulerKind {
        match self {
            Self::Straight { .. } => RulerKind::Straight,
            Self::Parallel { .. } => RulerKind::Parallel,
            Self::Radial { .. } => RulerKind::Radial,
            Self::Symmetry { .. } => RulerKind::Symmetry,
        }
    }
    pub fn handles(self) -> (Point, Option<Point>) {
        match self {
            Self::Straight { start, end } | Self::Parallel { start, end } => (start, Some(end)),
            Self::Radial { center } => (center, None),
            Self::Symmetry { center, end, .. } => (center, Some(end)),
        }
    }
    pub fn center(self) -> Option<Point> {
        match self {
            Self::Radial { center } | Self::Symmetry { center, .. } => Some(center),
            _ => None,
        }
    }
    pub fn symmetry(self) -> Option<Symmetry> {
        let Self::Symmetry { center, end, mode, sections } = self else { return None };
        Some(Symmetry { center, axis: unit(sub(end, center))?, mode, sections })
    }
    pub fn from_drag(kind: RulerKind, start: Point, end: Point) -> Self {
        match kind {
            RulerKind::Straight => Self::Straight { start, end },
            RulerKind::Parallel => Self::Parallel { start, end },
            RulerKind::Radial => Self::Radial { center: start },
            RulerKind::Symmetry => Self::Symmetry { center: start, end, mode: SymmetryMode::Mirror, sections: 2 },
        }
    }
    pub fn with_handles(self, start: Point, end: Point) -> Self {
        match self {
            Self::Symmetry { mode, sections, .. } => Self::Symmetry { center: start, end, mode, sections },
            _ => Self::from_drag(self.kind(), start, end),
        }
    }
    pub fn angle(self) -> Option<f32> {
        let (a, b) = self.handles();
        b.map(|b| (b.y - a.y).atan2(b.x - a.x))
    }
    pub fn turned_to(self, angle: f32) -> Self {
        let (a, Some(b)) = self.handles() else { return self };
        let half = if self.center().is_some() { 0. } else { 0.5 };
        let pivot = Point { x: a.x + (b.x - a.x) * half, y: a.y + (b.y - a.y) * half };
        let length = (b.x - a.x).hypot(b.y - a.y);
        let (sin, cos) = angle.sin_cos();
        let along = |t: f32| Point { x: pivot.x + cos * length * t, y: pivot.y + sin * length * t };
        self.with_handles(along(-half), along(1. - half))
    }
    pub fn translated(self, delta: Point) -> Self {
        let (a, b) = self.handles();
        let shift = |p: Point| Point { x: p.x + delta.x, y: p.y + delta.y };
        self.with_handles(shift(a), shift(b.unwrap_or(a)))
    }
    /// The same guide under a document transform, such as a straightened canvas.
    pub fn transformed(self, affine: crate::Affine) -> Self {
        let (a, b) = self.handles();
        self.with_handles(affine.map(a), affine.map(b.unwrap_or(a)))
    }
    pub fn validate(self) -> Result<(), DocumentError> {
        let (a, b) = self.handles();
        if [a, b.unwrap_or(a)].iter().any(|p| !(p.x * p.x + p.y * p.y).is_finite()) {
            return Err(DocumentError::InvalidRuler("Invalid ruler coordinates"));
        }
        if b.is_some_and(|b| unit(sub(b, a)).is_none()) {
            return Err(DocumentError::InvalidRuler("A ruler needs two distinct points"));
        }
        if matches!(self, Self::Symmetry { mode, sections, .. } if !mode.admits(sections)) {
            return Err(DocumentError::InvalidRuler("Unsupported number of symmetry sections"));
        }
        Ok(())
    }
    /// Distance to a visible ruler body; endpoints are tested separately by UI.
    pub fn distance(self, point: Point) -> f32 {
        let (a, b) = self.handles();
        let p = sub(point, a);
        if let Some(symmetry) = self.symmetry() {
            return symmetry.rays().map(|d| {
                let along = dot(p, d);
                if along <= 0. { p.x.hypot(p.y) } else { (p.x * d.y - p.y * d.x).abs() }
            }).fold(f32::INFINITY, f32::min);
        }
        b.and_then(|b| unit(sub(b, a))).map_or(p.x.hypot(p.y), |d| (p.x * d.y - p.y * d.x).abs())
    }
}

impl RulerConstraint {
    /// Predicted input can preview a ray but cannot choose its durable direction.
    pub fn resolve(&mut self, point: Point) {
        if self.direction.is_none() {
            self.direction = unit(sub(point, self.origin));
        }
    }
    pub fn project(self, point: Point) -> Point {
        let Some(d) = self.direction else {
            return point;
        };
        let t = dot(sub(point, self.origin), d);
        Point { x: self.origin.x + t * d.x, y: self.origin.y + t * d.y }
    }
    /// Compose the projection with a surface-to-document affine transform.
    /// Pressure, tilt, timestamps and prediction flags are unaffected.
    pub fn transform(self, m: [f32; 6]) -> [f32; 6] {
        let Some(d) = self.direction else { return m };
        let x = dot(d, Point { x: m[0], y: m[1] });
        let y = dot(d, Point { x: m[2], y: m[3] });
        let t = self.project(Point { x: m[4], y: m[5] });
        [d.x * x, d.y * x, d.x * y, d.y * y, t.x, t.y]
    }
    /// Clip the infinite guide to document bounds for the presentation overlay.
    pub fn clipped(self, bounds: Rect) -> Option<[Point; 2]> {
        let d = self.direction?;
        let mut range = [f32::NEG_INFINITY, f32::INFINITY];
        for (o, v, lo, hi) in [(self.origin.x, d.x, bounds.min.x, bounds.max.x), (self.origin.y, d.y, bounds.min.y, bounds.max.y)] {
            if v.abs() < 0.000001 {
                if o < lo || o > hi {
                    return None;
                }
            } else {
                let (a, b) = ((lo - o) / v, (hi - o) / v);
                range[0] = range[0].max(a.min(b));
                range[1] = range[1].min(a.max(b));
            }
        }
        (range[0] <= range[1]).then(|| range.map(|t| Point { x: self.origin.x + t * d.x, y: self.origin.y + t * d.y }))
    }
}

/// A nearby straight guide wins over global parallel/radial assistants. Among
/// global assistants, choose the closest anchor. This runs once per stroke.
pub fn choose_ruler<I, R>(rulers: I, point: Point, reach: f32) -> Option<RulerConstraint>
where
    I: IntoIterator<Item = R>,
    I::IntoIter: DoubleEndedIterator,
    R: std::borrow::Borrow<Ruler>,
{
    if !point.x.is_finite() || !point.y.is_finite() || !reach.is_finite() || reach < 0. {
        return None;
    }
    rulers
        .into_iter()
        .rev()
        .filter_map(|r| {
            let r = r.borrow();
            let (a, b) = r.geometry.handles();
            let delta = sub(point, a);
            let (distance, origin, direction) = match r.geometry {
                RulerGeometry::Straight { .. } => {
                    let distance = r.geometry.distance(point);
                    if distance > reach {
                        return None;
                    }
                    (distance, a, unit(sub(b?, a)))
                }
                RulerGeometry::Parallel { .. } => (reach + delta.x.hypot(delta.y), point, unit(sub(b?, a))),
                RulerGeometry::Radial { .. } => (reach + delta.x.hypot(delta.y), a, unit(delta)),
                RulerGeometry::Symmetry { .. } => return None,
            };
            Some((distance, RulerConstraint { origin, direction }))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, snap)| snap)
}

pub(crate) fn validate_rulers<'a>(rulers: impl IntoIterator<Item = &'a Ruler>) -> Result<(), DocumentError> {
    let mut ids = std::collections::BTreeSet::new();
    for r in rulers {
        if ids.len() >= MAX_RULERS {
            return Err(DocumentError::InvalidRuler("Too many rulers"));
        }
        if r.id.bytes() == [0; 16] || !ids.insert(r.id) {
            return Err(DocumentError::InvalidRuler("Invalid or duplicate ruler ID"));
        }
        r.geometry.validate()?;
    }
    Ok(())
}

impl crate::Document {
    pub fn rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        self.artwork.guides.iter().flat_map(|(_, _, g)| g.rulers.iter().copied())
            .filter(|r| r.layer.is_none_or(|layer| self.artwork.occurrences.resolve(layer).is_some()))
    }
    pub fn working_rulers(&self) -> impl DoubleEndedIterator<Item = Ruler> + '_ {
        self.rulers().filter(|r| !r.paused && self.ruler_reaches_active_layer(r))
    }
    pub fn ruler_reaches_active_layer(&self, ruler: &Ruler) -> bool {
        self.ruler_reaches(ruler, self.working.occurrence)
    }
    fn ruler_reaches(&self, ruler: &Ruler, from: Option<crate::OccurrenceHandle>) -> bool {
        self.ruler_distance(ruler, from).is_some()
    }
    fn ruler_distance(&self, ruler: &Ruler, from: Option<crate::OccurrenceHandle>) -> Option<usize> {
        let Some(layer) = ruler.layer else { return Some(usize::MAX) };
        let (owner, scene) = (self.artwork.occurrences.resolve(layer), self.scene());
        std::iter::successors(from, |at| scene.parent(*at)).position(|at| Some(at) == owner)
    }
    pub fn rulers_share_a_layer(&self, a: &Ruler, b: &Ruler) -> bool {
        let owner = |ruler: &Ruler| ruler.layer.and_then(|layer| self.artwork.occurrences.resolve(layer));
        a.layer.is_none() || b.layer.is_none() || self.ruler_reaches(a, owner(b)) || self.ruler_reaches(b, owner(a))
    }
    pub fn symmetry_guide(&self) -> Option<Ruler> {
        self.working_rulers().filter(|r| r.geometry.kind() == RulerKind::Symmetry)
            .min_by_key(|r| self.ruler_distance(r, self.working.occurrence))
    }
    pub fn symmetry(&self) -> Option<Symmetry> {
        self.symmetry_guide()?.geometry.symmetry()
    }
    pub(crate) fn rulers_moved_to_layer(&self, from: &std::collections::BTreeSet<crate::OccurrenceHandle>, to: crate::authored::PortableId) -> Option<crate::Edit> {
        let before: Vec<_> = self.rulers().collect();
        let moves = |layer| self.artwork.occurrences.resolve(layer).is_some_and(|owner| from.contains(&owner));
        let mut after: Vec<_> = before.iter().map(|r| Ruler { layer: r.layer.map(|layer| if moves(layer) { to } else { layer }), ..*r }).collect();
        let target = self.artwork.occurrences.resolve(to);
        let working = |r: &Ruler| !r.paused && r.geometry.kind() == RulerKind::Symmetry && (r.layer == Some(to) || self.ruler_reaches(r, target));
        let kept = self.symmetry_guide().filter(|lead| after.iter().any(|r| r.id == lead.id && working(r))).or_else(|| after.iter().copied().find(working));
        for ruler in after.iter_mut().filter(|r| working(r) && Some(r.id) != kept.map(|k| k.id)) { ruler.paused = true; }
        (after != before).then(|| self.ruler_edit(after).ok()).flatten()
    }
    pub fn ruler_edit(&self, rulers: Vec<Ruler>) -> Result<crate::Edit, DocumentError> {
        use crate::authored::*;
        validate_rulers(&rulers)?;
        let value = (!rulers.is_empty()).then_some(Guides { rulers });
        let mut edits = Vec::new();
        let mut guides = self.artwork.guides.iter();
        if let Some((h, _, _)) = guides.next() {
            edits.push(crate::Edit::Guides(RecordChange::replace(&self.artwork.guides, h, value)?));
            for (h, _, _) in guides {
                edits.push(crate::Edit::Guides(RecordChange::replace(&self.artwork.guides, h, None)?));
            }
        } else if let Some(value) = value {
            edits.push(crate::Edit::Guides(RecordChange::insert(&self.artwork.guides, value)));
        }
        Ok(crate::Edit::Batch(edits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authored::PortableId;
    use crate::{Document, Edit, Editor};
    fn identity(value: u8) -> PortableId {
        PortableId::from_bytes([value; 16])
    }
    fn p(x: f32, y: f32) -> Point {
        Point { x, y }
    }
    fn near(a: Point, b: Point) {
        assert!((a.x - b.x).hypot(a.y - b.y) < 0.0001, "{a:?} vs {b:?}");
    }
    #[test]
    fn constraints_are_local_stable_and_compose_with_affine_views() {
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) });
        assert!(choose_ruler([line], p(30., 40.), 12.).is_none());
        let snap = choose_ruler([line], p(30., 14.), 12.).unwrap();
        near(snap.project(p(200., 60.)), p(200., 10.));
        let parallel = Ruler::new(identity(2), RulerGeometry::Parallel { start: p(0., 0.), end: p(10., 10.) });
        let snap = choose_ruler([parallel, line], p(30., 40.), 12.).unwrap();
        near(snap.project(p(40., 40.)), p(35., 45.));
        let snap = choose_ruler([parallel, line], p(30., 14.), 12.).unwrap();
        near(snap.project(p(40., 80.)), p(40., 10.));
        let radial = Ruler::new(identity(3), RulerGeometry::Radial { center: p(5., 5.) });
        let mut snap = choose_ruler([radial], p(5., 5.), 12.).unwrap();
        assert_eq!(snap.direction, None);
        snap.resolve(p(15., 15.));
        snap.resolve(p(0., 50.));
        near(snap.project(p(25., 5.)), p(15., 15.));
        for m in [[1., 0., 0., 1., 0., 0.], [0., -2., 2., 0., 40., 30.], [-0.5, 0., 0., 0.5, -3., 9.]] {
            let transform = |m: [f32; 6], q: Point| p(m[0] * q.x + m[2] * q.y + m[4], m[1] * q.x + m[3] * q.y + m[5]);
            near(transform(snap.transform(m), p(42., -17.)), snap.project(transform(m, p(42., -17.))));
        }
        let clipped = snap.clipped(Rect { min: p(0., 0.), max: p(100., 80.) }).unwrap();
        near(clipped[0], p(0., 0.));
        near(clipped[1], p(80., 80.));
    }
    #[test]
    fn a_symmetry_guide_never_steers_a_stroke() {
        let line = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) });
        let mirror = Ruler::new(identity(2), RulerGeometry::from_drag(RulerKind::Symmetry, p(50., 50.), p(50., 0.)));
        assert!(choose_ruler([mirror], p(50., 50.), 12.).is_none());
        assert!(choose_ruler([line, mirror], p(50., 10.), 12.).is_some());
    }
    #[test]
    fn symmetry_guides_keep_their_sections_while_they_move_and_turn() {
        let guide = RulerGeometry::Symmetry { center: p(50., 50.), end: p(50., 20.), mode: SymmetryMode::Rotate, sections: 5 };
        let moved = guide.translated(p(10., -5.));
        assert_eq!(moved, RulerGeometry::Symmetry { center: p(60., 45.), end: p(60., 15.), mode: SymmetryMode::Rotate, sections: 5 });
        let turned = guide.turned_to(0.);
        assert_eq!(turned.center(), Some(p(50., 50.)));
        near(turned.handles().1.unwrap(), p(80., 50.));
        assert_eq!(turned.symmetry().unwrap().sections, 5);
        let line = RulerGeometry::Straight { start: p(0., 10.), end: p(100., 10.) }.turned_to(std::f32::consts::FRAC_PI_2);
        near(line.handles().0, p(50., -40.));
        near(line.handles().1.unwrap(), p(50., 60.));
        let mirror = RulerGeometry::from_drag(RulerKind::Symmetry, p(50., 50.), p(50., 20.));
        for (point, distance) in [(p(58., 0.), 8.), (p(47., 900.), 3.), (p(50., 50.), 0.)] {
            assert!((mirror.distance(point) - distance).abs() < 0.001);
        }
        let rays = RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., -10.), mode: SymmetryMode::Rotate, sections: 3 };
        assert!((rays.distance(p(0., 30.)) - 30. * (60_f32).to_radians().sin()).abs() < 0.001, "between two rays, not on a full line");
    }
    #[test]
    fn ruler_history_is_validated_atomic_and_does_not_change_paint() {
        let mut editor = Editor::new(Document::new(
            PortableId::random(),
            128,
            128,
            crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
        ));
        let paint = editor.document().artwork.paint.clone();
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.) });
        editor.perform(editor.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        assert!(editor.next_history_edit(false).is_some_and(|e| !e.changes_image(editor.document())));
        editor.undo().unwrap();
        assert!(editor.document().rulers().next().is_none());
        assert!(editor.next_history_edit(true).is_some_and(|e| !e.changes_image(editor.document())));
        editor.redo().unwrap();
        assert_eq!(editor.document().rulers().collect::<Vec<_>>(), [ruler]);
        let before = editor.document().clone();
        for bad in [
            vec![ruler, ruler],
            vec![Ruler { id: identity(0), ..ruler }],
            vec![Ruler::new(identity(2), RulerGeometry::Straight { start: p(0., 0.), end: p(0., 0.) })],
            vec![Ruler::new(identity(2), RulerGeometry::Radial { center: p(f32::NAN, 0.) })],
            vec![Ruler::new(identity(2), RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., 9.), mode: SymmetryMode::Mirror, sections: 5 })],
            vec![Ruler::new(identity(2), RulerGeometry::Symmetry { center: p(0., 0.), end: p(0., 9.), mode: SymmetryMode::Rotate, sections: 17 })],
        ] {
            let handle = editor.document().artwork.guides.iter().next().unwrap().0;
            let change = crate::authored::RecordChange::replace(
                &editor.document().artwork.guides,
                handle,
                Some(crate::authored::Guides { rulers: bad }),
            )
            .unwrap();
            let empty = crate::authored::RecordChange::replace(
                &editor.document().artwork.guides,
                handle,
                Some(crate::authored::Guides { rulers: Vec::new() }),
            )
            .unwrap();
            assert!(editor.perform(Edit::Batch(vec![Edit::Guides(empty), Edit::Guides(change)])).is_err());
            assert_eq!(editor.document(), &before);
        }
        assert_eq!(editor.document().artwork.paint, paint);
    }
    #[test]
    fn deleting_the_last_ruler_removes_its_record_and_undo_restores_it_exactly() {
        let mut editor = Editor::new(Document::new(
            PortableId::random(), 128, 128,
            crate::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
        ));
        let ruler = Ruler::new(identity(1), RulerGeometry::Straight { start: p(0., 0.), end: p(10., 20.) });
        editor.perform(editor.document().ruler_edit(vec![ruler]).unwrap()).unwrap();
        let guides = editor.document().artwork.guides.clone();
        editor.perform(editor.document().ruler_edit(Vec::new()).unwrap()).unwrap();
        assert!(editor.document().artwork.guides.is_empty());
        editor.undo().unwrap();
        assert_eq!(editor.document().artwork.guides, guides);
        editor.redo().unwrap();
        assert!(editor.document().artwork.guides.is_empty());
    }
}
