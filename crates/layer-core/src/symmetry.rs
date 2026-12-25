use crate::{Point, Rect};
use serde::{Deserialize, Serialize};
use std::f64::consts::TAU;

pub const MAX_SYMMETRY_SECTIONS: u8 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymmetryMode {
    #[default]
    Mirror,
    Rotate,
}

impl SymmetryMode {
    pub fn admits(self, sections: u8) -> bool {
        (2..=MAX_SYMMETRY_SECTIONS).contains(&sections) && (self == Self::Rotate || sections.is_multiple_of(2))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Symmetry {
    pub center: Point,
    pub axis: Point,
    pub mode: SymmetryMode,
    pub sections: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SymmetryCopy {
    center: Point,
    linear: [f32; 4],
}

fn turned([x, y]: [f64; 2], angle: f64) -> [f64; 2] {
    let (sin, cos) = angle.sin_cos();
    [cos * x - sin * y, sin * x + cos * y].map(|v| {
        if (v - v.round()).abs() < 1e-12 { v.round() } else { v }
    })
}

impl Symmetry {
    pub fn translated(self, delta: Point) -> Self {
        Self { center: Point { x: self.center.x + delta.x, y: self.center.y + delta.y }, ..self }
    }

    fn section(self) -> f64 { TAU / f64::from(self.sections) }

    pub fn rays(self) -> impl Iterator<Item = Point> {
        (0..self.sections).map(move |k| {
            let [x, y] = turned([self.axis.x.into(), self.axis.y.into()], f64::from(k) * self.section());
            Point { x: x as f32, y: y as f32 }
        })
    }

    pub fn reach(self, area: Rect) -> Rect {
        if area.is_empty() { return area; }
        self.copies().flat_map(|copy| area.corners().map(|corner| copy.point(corner)))
            .fold(area, |reach, p| reach.union(Rect { min: p, max: p }))
    }

    pub fn copies(self) -> impl ExactSizeIterator<Item = SymmetryCopy> + Clone {
        let [x, y] = [f64::from(self.axis.x), f64::from(self.axis.y)];
        (0..self.sections).map(move |k| {
            let mirrored = self.mode == SymmetryMode::Mirror && k % 2 == 1;
            let [cos, sin] = if mirrored {
                turned([x * x - y * y, 2. * x * y], f64::from(k + 1) * self.section())
            } else {
                turned([1., 0.], f64::from(k) * self.section())
            };
            let linear = if mirrored { [cos, sin, sin, -cos] } else { [cos, sin, -sin, cos] };
            SymmetryCopy { center: self.center, linear: linear.map(|v| v as f32) }
        })
    }
}

impl SymmetryCopy {
    pub const IDENTITY: Self = Self { center: Point { x: 0., y: 0. }, linear: [1., 0., 0., 1.] };

    pub fn all(symmetry: Option<Symmetry>) -> impl Iterator<Item = Self> + Clone {
        symmetry.is_none().then_some(Self::IDENTITY).into_iter().chain(symmetry.into_iter().flat_map(Symmetry::copies))
    }

    pub fn point(self, p: Point) -> Point {
        if self.linear == Self::IDENTITY.linear { return p; }
        let [x, y] = self.vector([p.x - self.center.x, p.y - self.center.y]);
        Point { x: self.center.x + x, y: self.center.y + y }
    }

    pub fn vector(self, [x, y]: [f32; 2]) -> [f32; 2] {
        let [a, b, c, d] = self.linear;
        [a * x + c * y, b * x + d * y]
    }

    pub fn mirrored(self) -> bool {
        self.linear[0] * self.linear[3] < self.linear[1] * self.linear[2]
    }

    pub fn angle(self, angle: f32) -> f32 {
        let turn = self.linear[1].atan2(self.linear[0]);
        if self.mirrored() { turn - angle } else { turn + angle }
    }

    pub fn affine(self) -> crate::Affine {
        let [a, b, c, d] = self.linear;
        let origin = self.point(Point::default());
        crate::Affine([a, b, c, d, origin.x, origin.y])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn symmetry(axis: [f32; 2], mode: SymmetryMode, sections: u8) -> Symmetry {
        let length = axis[0].hypot(axis[1]);
        Symmetry {
            center: Point { x: 300., y: 200. },
            axis: Point { x: axis[0] / length, y: axis[1] / length },
            mode,
            sections,
        }
    }

    fn near(a: Point, b: Point) {
        assert!((a.x - b.x).hypot(a.y - b.y) < 0.001, "{a:?} vs {b:?}");
    }

    #[test]
    fn a_vertical_mirror_reflects_exactly() {
        let copies = symmetry([0., 1.], SymmetryMode::Mirror, 2).copies().collect::<Vec<_>>();
        let p = Point { x: 123.4, y: 77.7 };
        assert_eq!(copies[0].point(p), p);
        assert_eq!(copies[1].point(p), Point { x: 300. - (p.x - 300.), y: p.y });
        assert!(!copies[0].mirrored() && copies[1].mirrored());
        assert_eq!(copies[1].vector([2., 3.]), [-2., 3.]);
    }

    #[test]
    fn copies_fill_every_section_once_and_turn_directions_with_positions() {
        for axis in [[0., 1.], [1., 0.], [3., 4.], [-2., 5.]] {
            for mode in [SymmetryMode::Mirror, SymmetryMode::Rotate] {
                for sections in (2..=MAX_SYMMETRY_SECTIONS).filter(|n| mode.admits(*n)) {
                    let symmetry = symmetry(axis, mode, sections);
                    let bearing = 0.3 * symmetry.section() as f32 + symmetry.axis.y.atan2(symmetry.axis.x);
                    let p = Point { x: 300. + 50. * bearing.cos(), y: 200. + 50. * bearing.sin() };
                    let mut seen = vec![false; usize::from(sections)];
                    for copy in symmetry.copies() {
                        let q = copy.point(p);
                        assert!(((q.x - 300.).hypot(q.y - 200.) - 50.).abs() < 0.001);
                        near(copy.affine().map(p), q);
                        let turned = copy.angle(bearing);
                        near(q, Point { x: 300. + 50. * turned.cos(), y: 200. + 50. * turned.sin() });
                        let around = f64::from(turned - symmetry.axis.y.atan2(symmetry.axis.x)).rem_euclid(TAU);
                        let section = (around / symmetry.section()) as usize;
                        assert!(!std::mem::replace(&mut seen[section], true), "{mode:?} {sections}: section {section}");
                        assert_eq!(copy.mirrored(), mode == SymmetryMode::Mirror && section % 2 == 1);
                    }
                    assert_eq!(symmetry.rays().count(), usize::from(sections));
                }
            }
        }
    }
}
