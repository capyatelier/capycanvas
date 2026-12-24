//! One conservative tile plan for brush allocation, copies and evaluation.
use super::*;

pub(super) fn plan_packet(packet:FramePacket<'_>,extent:impl Fn(SourceTarget)->[u32;2])->Result<Vec<Vec<BrushTile>>,GpuRasterError> {
    packet.dab_batches.iter().map(|batch| {
        let start=batch.first_dab as usize;let end=start.checked_add(batch.dab_count as usize).ok_or(GpuRasterError::InvalidDabRange)?;
        let dabs=packet.dabs.get(start..end).ok_or(GpuRasterError::InvalidDabRange)?;
            if let Some(index) = batch.preview_end {
                let dab = dabs
                    .get(index as usize)
                    .ok_or(GpuRasterError::InvalidDabRange)?;
                if batch.kind != DabBatchKind::Preview
                    || !dab.is_completion()
                    || dab.previous_contact[2..] != [0.; 2]
                {
                    return Err(GpuRasterError::InvalidDabRange);
                }
            }
        if crate::watercolor::simulated(batch) || is_stamp_batch(batch) {
            return Ok(Vec::new());
        }
        Ok(plan(batch,dabs,extent(batch.target)))
    }).collect()
}

#[derive(Clone)]
pub(super) struct BrushTile {
    pub coordinate: [u32; 2],
    pub local: PixelRect,
    pub dabs: std::ops::Range<u32>,
    // Empty for a contiguous range; otherwise only intersecting contacts.
    pub indices: Vec<u32>,
}

pub(super) fn destinations<'a>(tiles: &'a [BrushTile], damage: PixelRect, rectangular: bool, first_dab: u32) -> std::borrow::Cow<'a, [BrushTile]> {
    if !rectangular { return std::borrow::Cow::Borrowed(tiles); }
    std::borrow::Cow::Owned(page_coordinates(damage).map(|coordinate| BrushTile {
        coordinate, local: PixelRect::full([PAGE_SIZE; 2]),
        dabs: tiles.iter().find(|tile| tile.coordinate == coordinate)
            .map_or(first_dab..first_dab, |tile| tile.dabs.clone()), indices: Vec::new(),
    }).collect())
}

pub(super) fn preview_end_bounds(batch: &DabBatch, dabs: &[Dab]) -> Option<layer_core::Rect> {
    if batch.kind != DabBatchKind::Preview || !dry_material::dry_flow(&batch.style) {
        return None;
    }
    batch
        .preview_end
        .and_then(|i| dabs.get(i as usize))
        .map(|d| d.bounds())
}

pub(super) fn plain_preview_page(end: Option<layer_core::Rect>, coordinate: [u32; 2]) -> bool {
    end.is_some_and(|end| end.intersect(page_rect(coordinate).to_rect()).is_empty())
}

fn contact_radius(dab: Dab, contact: &layer_core::BrushContact) -> f32 {
    let axes = [dab.radii[0], dab.radii[1], dab.previous[0], dab.previous[1]];
    let maximum = axes.into_iter().fold(0.005_f32, f32::max)
        * if contact.corner().is_some() { std::f32::consts::SQRT_2 } else { 1. };
    if contact.dry.is_some() { return maximum + 1.; }
    let minimum = axes.into_iter().fold(f32::INFINITY, f32::min).max(0.005);
    let low_pressure = dab.contact[0].min(dab.previous_contact[0]).clamp(0., 1.);
    let high_pressure = dab.contact[0].max(dab.previous_contact[0]).clamp(0., 1.);
    // evolving_contact's outer edge is boundary + half an AA pixel; roughness
    // and pooling are the only terms that expand it. Interpolated/rotated
    // ellipses stay inside the largest endpoint radius. The shader also rejects
    // radius > 1.45, independently of the material parameters.
    let expansion = (1.0
        + 0.5 * (1.5 - 0.5 * low_pressure) * contact.edge_roughness
        + 0.12 * (0.3 + 0.7 * high_pressure) * contact.pooling
        + 0.5 * (1.0 / minimum).min(1.0))
    .min(1.45);
    maximum * expansion + 1.0
}


fn completion_plane(
    dab: Dab,
    contact: Option<&layer_core::BrushContact>,
) -> Option<([f32; 2], f32)> {
    let dry=contact?.dry?;
    if !dab.is_completion() || dry.corner!=0. || dry.relief_offset!=0.
        || dab.radii[0].min(dab.radii[1]) < 8.
    {
        return None;
    }
    let directions = dab
        .previous_contact
        .as_chunks::<2>()
        .0
        .iter()
        .filter(|v| **v != [0.; 2]);
    let count = directions.clone().count();
    if count == 0 {
        return None;
    }
    let [c,s]=dab.rotation;
    let m=[c/dab.radii[0],s/dab.radii[0],-s/dab.radii[1],c/dab.radii[1]];
    let mut normal=[0.;2];
    for direction in directions {
        let v=[-(m[0]*direction[0]+m[1]*direction[1]),-(m[2]*direction[0]+m[3]*direction[1])];
        let length=v[0].hypot(v[1]).max(1e-12);
        normal[0]+=v[0]/length;normal[1]+=v[1]/length;
    }
    Some((
        [
            m[0] * normal[0] + m[2] * normal[1],
            m[1] * normal[0] + m[3] * normal[1],
        ],
        if count == 1 { -1. } else { 0. },
    ))
}

struct LaidByStartPose {
    start: [f32; 2],
    solid_middle: Option<[f32; 4]>,
    behind_travel: Option<([f32; 4], [f32; 2])>,
    growth: f32,
    rectangular: bool,
}
impl LaidByStartPose {
    const CELL: u32 = 32;

    fn new(dab: Dab, style: &layer_render::DabStyle) -> Option<Self> {
        let contact = style.contact.filter(|c| c.dry.is_none() && c.bristles.is_none())?;
        let unstreaked = contact.fiber_strength == 0. && contact.breakup == 0.;
        let plain = unstreaked && contact.paper == 0. && contact.edge_roughness == 0. && contact.pooling == 0. && contact.depletion == 0.;
        let full = dab.flow * dab.color_rgba_linear[3] >= 1.;
        if style.execution != BrushExecution::Dry || style.rendering.accumulation != BrushAccumulation::Uniform
            || full && !(plain && style.full_contacts_cover_end_pose) || dab.previous[0] <= 0. || dab.motion[0].powi(2) + dab.motion[1].powi(2) <= 0.000001 {
            return None;
        }
        let frame = |axes: [f32; 2], [c, s]: [f32; 2]| [c / axes[0], s / axes[0], -s / axes[1], c / axes[1]];
        let start_axes = [dab.previous[0], dab.previous[1]].map(|v| v.max(0.005));
        let length = dab.previous[2].hypot(dab.previous[3]).max(0.00001);
        let start_rotation = [dab.previous[2] / length, dab.previous[3] / length];
        let short = start_axes[0].min(start_axes[1]);
        let rim = (short * (1. - dab.hardness)).max(1.) + 1.;
        let solid = start_axes.map(|v| if contact.rectangular { v - rim } else { v * (1. - rim / short) });
        let shape = midpoint_contact(dab);
        let reach = |radii: [f32; 2]| radii[0] / shape.radii[0] + radii[1] / shape.radii[1];
        let growth = (reach(dab.radii) / reach(start_axes) - 1.).max(0.);
        let unchanged = dab.previous == [dab.radii[0], dab.radii[1], dab.rotation[0], dab.rotation[1]];
        let metric = frame(shape.radii, shape.rotation);
        Some(Self {
            start: [dab.center.x - dab.motion[0], dab.center.y - dab.motion[1]],
            solid_middle: (plain && solid[0].min(solid[1]) > 0.).then(|| frame(solid, start_rotation)),
            behind_travel: (unstreaked && (unchanged || !contact.rectangular)).then(|| (metric, Self::map(metric, dab.motion))),
            growth,
            rectangular: contact.rectangular,
        })
    }

    fn map(m: [f32; 4], p: [f32; 2]) -> [f32; 2] {
        [m[0] * p[0] + m[1] * p[1], m[2] * p[0] + m[3] * p[1]]
    }

    fn holds(&self, area: PixelRect) -> bool {
        let every_corner = |metric: [f32; 4], inside: &dyn Fn([f32; 2]) -> bool| area.to_rect().corners().iter()
            .all(|p| inside(Self::map(metric, [p.x - self.start[0], p.y - self.start[1]])));
        self.solid_middle.is_some_and(|metric| every_corner(metric, &|[x, y]| {
            if self.rectangular { x.abs().max(y.abs()) <= 1. } else { x * x + y * y <= 1. }
        })) || self.behind_travel.is_some_and(|(metric, travel)| every_corner(metric, &|[x, y]| {
            let along = [x * travel[0], y * travel[1]];
            if self.rectangular { along[0].max(along[1]) <= 0. } else { along[0] + along[1] + self.growth * (x * x + y * y) <= 0. }
        }))
    }

    fn rest(&self, area: PixelRect) -> PixelRect {
        let cells = |low: u32, high: u32| (low / Self::CELL..high.div_ceil(Self::CELL)).map(move |i| [low.max(i * Self::CELL), high.min((i + 1) * Self::CELL)]);
        cells(area.min_y(), area.max_y()).flat_map(|y| cells(area.min_x(), area.max_x()).map(move |x| PixelRect::new(x[0], y[0], x[1], y[1])))
            .filter(|&cell| !self.holds(cell)).fold(PixelRect::EMPTY, PixelRect::union)
    }
}

/// Everything a fan span paints lies in the convex hull of its contact
/// rectangles at the start and end poses, widened by the bulge of a roll and
/// antialiasing. Each hull edge is a constraint `normal · p <= limit`.
struct FanRegion {
    bounds: layer_core::Rect,
    edges: Vec<([f64; 2], f64)>,
}

impl FanRegion {
    fn new(dab: Dab) -> Self {
        let turn = fan_turn(dab).abs();
        let end = [f64::from(dab.center.x), f64::from(dab.center.y)];
        let start = [end[0] - f64::from(dab.motion[0]), end[1] - f64::from(dab.motion[1])];
        let (width, depth) = (dab.previous[1].max(dab.radii[1]).max(0.5), dab.previous[0].max(dab.radii[0]).max(0.5));
        let margin = f64::from(turn * width.max(depth) * 0.5 + 2.);
        let mut corners = Vec::with_capacity(8);
        for (centre, normal, width, depth) in [
            (start, [dab.previous[2], dab.previous[3]], dab.previous[1], dab.previous[0]),
            (end, dab.rotation, dab.radii[1], dab.radii[0]),
        ] {
            let normal = [f64::from(normal[0]), f64::from(normal[1])];
            let fan = [-normal[1], normal[0]];
            let (w, d) = (f64::from(width.max(0.5)) + margin, f64::from(depth.max(0.5)) + margin);
            for (a, b) in [(1., 1.), (1., -1.), (-1., -1.), (-1., 1.)] {
                corners.push([
                    centre[0] + fan[0] * w * a + normal[0] * d * b,
                    centre[1] + fan[1] * w * a + normal[1] * d * b,
                ]);
            }
        }
        let hull = convex_hull(corners);
        let (mut min, mut max) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &hull {
            for i in 0..2 {
                min[i] = min[i].min(p[i]);
                max[i] = max[i].max(p[i]);
            }
        }
        let edges = (0..hull.len())
            .map(|i| {
                let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
                let normal = [b[1] - a[1], a[0] - b[0]];
                (normal, normal[0] * a[0] + normal[1] * a[1])
            })
            .collect();
        Self {
            bounds: layer_core::Rect {
                min: layer_core::Point { x: min[0] as f32, y: min[1] as f32 },
                max: layer_core::Point { x: max[0] as f32, y: max[1] as f32 },
            },
            edges,
        }
    }

    /// The bounds of this region within one tile, if any.
    fn clip(&self, tile: layer_core::Rect) -> Option<layer_core::Rect> {
        let corners = [
            tile.min,
            layer_core::Point { x: tile.max.x, y: tile.min.y },
            tile.max,
            layer_core::Point { x: tile.min.x, y: tile.max.y },
        ];
        let mut polygon: Vec<[f64; 2]> = corners
            .iter()
            .map(|p| [f64::from(p.x), f64::from(p.y)])
            .collect();
        for plane in &self.edges {
            polygon = clip_polygon(&polygon, *plane);
        }
        polygon.iter().fold(None, |result: Option<layer_core::Rect>, p| {
            let q = layer_core::Point { x: p[0] as f32, y: p[1] as f32 };
            let rect = layer_core::Rect { min: q, max: q };
            Some(result.map_or(rect, |r| r.union(rect)))
        })
    }
}

/// A bristle fan span's roll between its two poses.
fn fan_turn(dab: Dab) -> f32 {
    (dab.previous[2] * dab.rotation[1] - dab.previous[3] * dab.rotation[0])
        .atan2(dab.previous[2] * dab.rotation[0] + dab.previous[3] * dab.rotation[1])
}

/// Counter-clockwise hull by Andrew's monotone chain.
fn convex_hull(mut points: Vec<[f64; 2]>) -> Vec<[f64; 2]> {
    points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    let cross = |o: [f64; 2], a: [f64; 2], b: [f64; 2]| (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0]);
    let mut hull: Vec<[f64; 2]> = Vec::with_capacity(points.len() * 2);
    for pass in 0..2 {
        let floor = hull.len();
        for index in 0..points.len() {
            let p = if pass == 0 { points[index] } else { points[points.len() - 1 - index] };
            while hull.len() >= floor + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 0. {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

fn clip_polygon(polygon: &[[f64; 2]], (normal, limit): ([f64; 2], f64)) -> Vec<[f64; 2]> {
    let side = |p: [f64; 2]| normal[0] * p[0] + normal[1] * p[1] - limit;
    let mut output = Vec::with_capacity(polygon.len() + 1);
    for i in 0..polygon.len() {
        let a = polygon[i];
        let b = polygon[(i + 1) % polygon.len()];
        let (sa, sb) = (side(a), side(b));
        if sa <= 0. {
            output.push(a);
        }
        if (sa <= 0.) != (sb <= 0.) {
            let t = sa / (sa - sb);
            output.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
        }
    }
    output
}

fn contact_bounds(mut dab: Dab, radius: f32, corner: Option<f32>) -> layer_core::Rect {
    if dab.previous[0] <= 0.0 {
        if corner.is_none() { return dab.bounds(); }
        dab.previous = [dab.radii[0], dab.radii[1], dab.rotation[0], dab.rotation[1]];
    }
    // Each interpolated ellipse is enclosed by the maximum endpoint axes.
    // Bound their support over the entire rotation arc, including interior
    // extrema. Endpoint rectangles alone miss a nib rotating through an axis.
    let axes = [
        dab.radii[0].max(dab.previous[0]).max(0.005),
        dab.radii[1].max(dab.previous[1]).max(0.005),
    ];
    let start_angle = dab.previous[3].atan2(dab.previous[2]);
    let end_angle = dab.rotation[1].atan2(dab.rotation[0]);
    let delta = (end_angle - start_angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    let (lo, hi) = (
        start_angle.min(start_angle + delta),
        start_angle.max(start_angle + delta),
    );
    let expansion = (radius - 1.) / axes[0].max(axes[1]);
    let half = [0., std::f32::consts::FRAC_PI_2].map(|offset| {
        if let Some(corner) = corner {
            let rim = corner * axes[0].min(axes[1]);
            let face = axes.map(|v| v-rim);
            let support = |angle: f32| {
                let (sin, cos) = (angle-offset).sin_cos();
                face[0]*cos.abs()+face[1]*sin.abs()+rim
            };
            let mut maximum = support(lo).max(support(hi));
            let peak = face[1].atan2(face[0]);
            for angle in [peak, -peak] {
                let base = offset+angle;
                let next = base+((lo-base)/std::f32::consts::PI).ceil()*std::f32::consts::PI;
                if next <= hi+0.00001 { maximum = face[0].hypot(face[1])+rim; }
            }
            return maximum+1.;
        }
        let support = |angle: f32| {
            let (sin, cos) = (angle - offset).sin_cos();
            (axes[0] * cos).hypot(axes[1] * sin)
        };
        let peak = offset
            + if axes[0] >= axes[1] {
                0.
            } else {
                std::f32::consts::FRAC_PI_2
            };
        let next_peak = peak + ((lo - peak) / std::f32::consts::PI).ceil() * std::f32::consts::PI;
        let maximum = if next_peak <= hi + 0.00001 {
            axes[0].max(axes[1])
        } else {
            support(lo).max(support(hi))
        };
        maximum * expansion + 1.
    });
    let start = [dab.center.x - dab.motion[0], dab.center.y - dab.motion[1]];
    layer_core::Rect {
        min: layer_core::Point {
            x: dab.center.x.min(start[0]) - half[0],
            y: dab.center.y.min(start[1]) - half[1],
        },
        max: layer_core::Point {
            x: dab.center.x.max(start[0]) + half[0],
            y: dab.center.y.max(start[1]) + half[1],
        },
    }
}

/// An ellipse metric turns a steady swept nib into a unit-radius capsule.
/// For a changing pose, enlarge it by the maximum singular value of the
/// intermediate rotation in that metric. Endpoint axis maxima enclose every
/// interpolated size; this also preserves pressure and orientation extrema.
struct ContactHull {
    transform: layer_core::Affine,
    dab: Dab,
    radius: f32,
}
impl ContactHull {
    fn new(dab: Dab, radius: f32) -> Self {
        let axes = [
            dab.radii[0].max(dab.previous[0]).max(0.005),
            dab.radii[1].max(dab.previous[1]).max(0.005),
        ];
        let angle = dab.previous[3].atan2(dab.previous[2]);
        let turn = (dab.rotation[1].atan2(dab.rotation[0]) - angle + std::f32::consts::PI)
            .rem_euclid(std::f32::consts::TAU)
            - std::f32::consts::PI;
        let (sin, cos) = (angle + turn * 0.5).sin_cos();
        let transform = layer_core::Affine([
            cos / axes[0],
            -sin / axes[1],
            sin / axes[0],
            cos / axes[1],
            -(dab.center.x * cos + dab.center.y * sin) / axes[0],
            (dab.center.x * sin - dab.center.y * cos) / axes[1],
        ]);
        let k = 0.5 * (axes[0] / axes[1] - axes[1] / axes[0]).abs() * (turn * 0.5).sin().abs();
        let stretch = (1. + k * k).sqrt() + k;
        let expansion = (radius - 1.) / axes[0].max(axes[1]);
        Self {
            transform,
            dab: Dab {
                center: layer_core::Point::default(),
                motion: [
                    (dab.motion[0] * cos + dab.motion[1] * sin) / axes[0],
                    (-dab.motion[0] * sin + dab.motion[1] * cos) / axes[1],
                ],
                ..dab
            },
            radius: expansion * stretch + 1. / axes[0].min(axes[1]),
        }
    }
    fn touches(&self, tile: layer_core::Rect) -> bool {
        let transform = self.transform;
        let corners = [
            tile.min,
            layer_core::Point {
                x: tile.max.x,
                y: tile.min.y,
            },
            tile.max,
            layer_core::Point {
                x: tile.min.x,
                y: tile.max.y,
            },
        ]
        .map(|p| {
            let p = transform.map(p);
            [f64::from(p.x), f64::from(p.y)]
        });
        capsule_touches_quad(
            self.dab.motion.map(f64::from),
            f64::from(self.radius),
            corners,
        )
    }
}

// Exact distance from a center segment to the inverse-mapped tile. Keeping
// the quadrilateral avoids adding another axis-aligned bounding box around a
// rotated thin nib; those empty corners otherwise cost paint and composition.
fn capsule_touches_quad(motion: [f64; 2], radius: f64, corners: [[f64; 2]; 4]) -> bool {
    let sub = |a: [f64; 2], b: [f64; 2]| [a[0] - b[0], a[1] - b[1]];
    let cross = |a: [f64; 2], b: [f64; 2]| a[0] * b[1] - a[1] * b[0];
    let start = motion.map(|v| -v);
    let winding = cross(sub(corners[1], corners[0]), sub(corners[2], corners[1])).signum();
    let (mut enter, mut exit) = (0.0_f64, 1.0_f64);
    for i in 0..4 {
        let edge = sub(corners[(i + 1) % 4], corners[i]);
        let offset = cross(edge, sub(start, corners[i])) * winding;
        let slope = cross(edge, motion) * winding;
        if slope == 0. {
            if offset < 0. {
                exit = -1.;
            }
        } else if slope > 0. {
            enter = enter.max(-offset / slope);
        } else {
            exit = exit.min(-offset / slope);
        }
    }
    if enter <= exit {
        return true;
    }
    let point_segment = |point: [f64; 2], a: [f64; 2], b: [f64; 2]| {
        let d = sub(b, a);
        let p = sub(point, a);
        let length2 = d[0] * d[0] + d[1] * d[1];
        let t = if length2 > 0. {
            ((p[0] * d[0] + p[1] * d[1]) / length2).clamp(0., 1.)
        } else {
            0.
        };
        (p[0] - t * d[0]).powi(2) + (p[1] - t * d[1]).powi(2)
    };
    let mut distance = f64::INFINITY;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        distance = distance
            .min(point_segment(start, a, b))
            .min(point_segment([0.; 2], a, b))
            .min(point_segment(a, start, [0.; 2]));
    }
    distance <= radius * radius
}

fn changes_pages_only_where_fed(batch: &DabBatch) -> bool {
    let style = &batch.style;
    batch.kind == DabBatchKind::Persistent && matches!(batch.target, SourceTarget::Paint(_))
        && style.execution == BrushExecution::Dry && style.mode == DabMode::Paint && !style.alpha_locked
        && !style.contact.is_some_and(|contact| contact.bristles.is_some())
}

fn feeds_no_paint(dab: &Dab) -> bool {
    dab.flow == 0. || dab.color_rgba_linear[3] == 0.
}

pub(super) fn plan(batch: &DabBatch, dabs: &[Dab], extent: [u32; 2]) -> Vec<BrushTile> {
    if let Some(context) = &batch.style.liquify && context.amount.is_some() {
        return context.field.iter().flat_map(|f| f.tiles()).map(|coordinate| BrushTile {
            coordinate, local: PixelRect::full([PAGE_SIZE; 2]), dabs: 0..0, indices: Vec::new(),
        }).collect();
    }
    let damage = batch_pixel_rect(batch, extent);
    if dabs.is_empty() || damage.is_empty() {
        return Vec::new();
    }
    if !pointwise(&batch.style) && (!stable_blender(&batch.style) || batch.style.rendering.edge_after_stroke) {
        // Nonlocal materials retain their complete dependency sequence/region.
        return page_coordinates(damage)
            .map(|coordinate| BrushTile {
                coordinate,
                local: damage
                    .intersect(page_rect(coordinate))
                    .page_local(coordinate),
                dabs: batch.first_dab..batch.first_dab + batch.dab_count,
                indices: Vec::new(),
            })
            .collect();
    }
    let contact = batch.style.contact.as_ref();
    let fan = contact.is_some_and(|c| c.bristles.is_some());
    let end = preview_end_bounds(batch, dabs);
    let unfed_dabs_are_identities = changes_pages_only_where_fed(batch);
    let mut tiles = std::collections::BTreeMap::<_, BrushTile>::new();
    for (index, original) in dabs.iter().enumerate() {
        if unfed_dabs_are_identities && feeds_no_paint(original) {
            continue;
        }
        let lift = end.is_some() && original.preview_tag() == layer_render::DabPreview::LiftOnly;
        if lift && end.is_some_and(|end| original.bounds().intersect(end).is_empty()) {
            continue;
        }
        let shape=if pointwise(&batch.style) && batch.style.rendering.accumulation==BrushAccumulation::Flow
            && contact.is_some_and(|c|c.dry.is_some_and(|d|d.corner==0.)) {midpoint_contact(*original)} else {*original};
        let dab=&shape;
        let plane=completion_plane(*dab,contact);
        let radius = contact.filter(|_| !fan).map_or(0., |contact| contact_radius(*dab, contact));
        let hull = (contact.is_some() && !fan && dab.previous[0] > 0.)
            .then(|| ContactHull::new(*dab, radius));
        let region = fan.then(|| FanRegion::new(*dab));
        let footprint = if let Some(region) = &region {
            region.bounds
        } else if contact.is_some() {
            contact_bounds(*dab, radius, contact.and_then(|c| c.corner()))
        } else {
            dab.bounds()
        };
        let bounds = pixel_rect(footprint, extent).intersect(damage);
        if bounds.is_empty() {
            continue;
        }
        let laid = LaidByStartPose::new(*original, &batch.style).filter(|_| matches!(batch.target, SourceTarget::Paint(_)));
        let index = batch.first_dab + index as u32;
        for coordinate in page_coordinates(bounds) {
            if lift && plain_preview_page(end, coordinate) {
                continue;
            }
            if let Some((normal, limit)) = plane {
                let tile=page_rect(coordinate).intersect(bounds);
                let far=[if normal[0]>0. {tile.max_x()} else {tile.min_x()},
                    if normal[1]>0. {tile.max_y()} else {tile.min_y()}];
                if normal[0]*(far[0] as f32-dab.center.x)+normal[1]*(far[1] as f32-dab.center.y)
                    + normal[0].abs()
                    + normal[1].abs()
                    <= limit
                {
                    continue;
                }
            }
            let mut clipped = bounds;
            if let Some(region) = &region {
                let tile = page_rect(coordinate);
                let rect = layer_core::Rect {
                    min: layer_core::Point { x: tile.min_x() as f32, y: tile.min_y() as f32 },
                    max: layer_core::Point { x: tile.max_x() as f32, y: tile.max_y() as f32 },
                };
                let Some(area) = region.clip(rect) else {
                    continue;
                };
                let area = layer_core::Rect {
                    min: layer_core::Point { x: area.min.x - 1., y: area.min.y - 1. },
                    max: layer_core::Point { x: area.max.x + 1., y: area.max.y + 1. },
                };
                clipped = pixel_rect(area, extent).intersect(bounds);
                if clipped.is_empty() {
                    continue;
                }
            }
            if let Some(hull) = &hull {
                let tile = page_rect(coordinate);
                let rect = tile.to_rect();
                if !hull.touches(rect) {
                    continue;
                }
            }
            let mut area = clipped.intersect(page_rect(coordinate));
            if let Some(laid) = &laid {
                area = laid.rest(area);
                if area.is_empty() {
                    continue;
                }
            }
            let local = area.page_local(coordinate);
            // Match page_coordinates' row-major order without a second sort.
            let tile = tiles
                .entry([coordinate[1], coordinate[0]])
                .or_insert(BrushTile {
                    coordinate,
                    local,
                    dabs: index..index + 1,
                    indices: Vec::new(),
                });
            tile.local = tile.local.union(local);
            if tile.indices.is_empty() && tile.dabs.end < index {
                tile.indices.extend(tile.dabs.clone());
            }
            if !tile.indices.is_empty() { tile.indices.push(index); }
            tile.dabs.end = index + 1;
        }
    }
    tiles.into_values().collect()
}

/// A source tile's influence on the document composite. Placed display images
/// reduce by at most 256; include one such texel for the bilinear footprint.
/// Identity placement reads aligned pixels and needs no sampling halo.
pub(super) fn document_damage(
    scene: SceneView<'_>,
    id: SourceTarget,
    local: PixelRect,
    extent: [u32; 2],
) -> PixelRect {
    let offset = scene.target_offset(id);
    if offset == [0; 2] {
        return local.intersect(PixelRect::full(extent));
    }
    if local.is_empty() {
        return PixelRect::EMPTY;
    }
    let halo = PAGE_SIZE as f32;
    pixel_rect(
        (layer_core::Rect {
            min: layer_core::Point {
                x: local.min_x() as f32 - halo,
                y: local.min_y() as f32 - halo,
            },
            max: layer_core::Point {
                x: local.max_x() as f32 + halo,
                y: local.max_y() as f32 + halo,
            },
        }).translated(layer_core::offsets::point(offset)),
        extent,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_landing_bodies_plan_only_the_pages_that_can_be_owned() {
        use layer_render::DabPreview;
        let style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
        let body = Dab {
            center: layer_core::Point { x: 380., y: 128. },
            radii: [20.; 2],
            previous: [20., 20., 1., 0.],
            motion: [8., 0.],
            ..crate::layer_tests::dab([1.; 4])
        };
        let mut landing = body;
        landing.motion = [300., 0.];
        let far = Dab {
            center: layer_core::Point { x: 64., y: 128. },
            ..body
        };
        let end = body.completion([-1., 0.], [0.; 2], 1.);
        let main = Dab {
            center: layer_core::Point { x: 650., y: 128. },
            motion: [270., 0.],
            ..body
        };
        let dabs = [
            body,
            landing.with_preview_tag(DabPreview::LiftOnly),
            far.with_preview_tag(DabPreview::LiftOnly),
            end,
            main.with_preview_tag(DabPreview::MainOnly),
        ];
        let mut batch = crate::test_support::dab_batch(
            SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
            style,
            layer_core::Rect::from_extent([1024, 256]),
        );
        batch.kind = DabBatchKind::Preview;
        batch.first_dab = 7;
        batch.dab_count = dabs.len() as u32;
        batch.preview_end = Some(3);
        let tiles = plan(&batch, &dabs, [1024, 256]);
        assert_eq!(
            tiles.iter().map(|tile| tile.coordinate).collect::<Vec<_>>(),
            [[1, 0], [2, 0]]
        );
        assert_eq!(tiles[0].indices, [7, 8, 10, 11]);
        assert_eq!(tiles[1].dabs, 11..12);
        assert!(tiles[1].indices.is_empty());
    }

    #[test]
    fn completion_tiles_omit_the_inner_turn_without_clipping_the_outer_contact() {
        let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
        style.contact.as_mut().unwrap().dry.as_mut().unwrap().relief_offset=0.;
        let ordinary=Dab {
            center:layer_core::Point {x:512.5,y:512.5},radii:[400.;2],rotation:[1.,0.],
            color_rgba_linear:[1.;4],flow:1.,hardness:0.5,texture_sign:[1.;2],
            material:[0.;4],motion:[0.;2],previous:[400.,400.,1.,0.],
            contact:[1.,0.,0.,0.],previous_contact:[1.,0.,0.,0.],
        };
        let mut batch=crate::test_support::dab_batch(SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),style,ordinary.bounds());
        batch.dab_count=1;
        let full=plan(&batch,&[ordinary],[1024;2]);
        let completed=ordinary.completion([-1.,0.],[0.,1.],1.);
        let tiles=plan(&batch,&[completed],[1024;2]);
        assert!(tiles.len()<full.len());
        for y in (0..1024).step_by(8) {for x in (0..1024).step_by(8) {
            let offset=[x as f32-512.,y as f32-512.];
            if offset[0].hypot(offset[1])>=400. || offset[0]<=offset[1] {continue;}
            assert!(tiles.iter().any(|t|t.coordinate==[x/256,y/256]),"missing outer contact at {x},{y}");
        }}
        let cap=ordinary.completion([-1.,0.],[0.;2],1.);
        assert_eq!(plan(&batch,&[cap],[1024;2]).len(),full.len());
    }

    #[test]
    fn end_and_start_cap_zero_planes_preserve_both_halves_of_the_pass() {
        let mut style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
        style
            .contact
            .as_mut()
            .unwrap()
            .dry
            .as_mut()
            .unwrap()
            .relief_offset = 0.;
        for angle in [0f32, 0.4, 1.1] {
            for radii in [[60f32, 18.], [400., 150.]] {
                let (s, c) = angle.sin_cos();
                let ordinary = Dab {
                    center: layer_core::Point { x: 1024., y: 1024. },
                    radii,
                    rotation: [c, s],
                    previous: [radii[0], radii[1], c, s],
                    ..crate::layer_tests::dab([1.; 4])
                };
                for direction in [[1f32, 0.], [-1., 0.], [0.3, 0.7]] {
                    for start in [false, true] {
                        let cap = if start {
                            ordinary.completion([0.; 2], direction, 1.)
                        } else {
                            ordinary.completion(direction, [0.; 2], 1.)
                        };
                        let (normal, limit) =
                            completion_plane(cap, style.contact.as_ref()).unwrap();
                        let metric = [c / radii[0], s / radii[0], -s / radii[1], c / radii[1]];
                        let v = [
                            -metric[0] * direction[0] - metric[1] * direction[1],
                            -metric[2] * direction[0] - metric[3] * direction[1],
                        ];
                        let n = v[0].hypot(v[1]);
                        let v = v.map(|x| x / n);
                        let exposure = |point: [f32; 2]| {
                            let delta = [point[0] - cap.center.x, point[1] - cap.center.y];
                            let o = [
                                metric[0] * delta[0] + metric[1] * delta[1],
                                metric[2] * delta[0] + metric[3] * delta[1],
                            ];
                            if o[0] * o[0] + o[1] * o[1] > 1. {
                                return 0.;
                            }
                            let along = o[0] * v[0] + o[1] * v[1];
                            let across = o[0] * v[1] - o[1] * v[0];
                            let reach = (1. - across * across).max(0.).sqrt();
                            if reach == 0. {
                                0.
                            } else {
                                (0.5 + along / (2. * reach)).clamp(0., 1.)
                            }
                        };
                        for offset in [-0.5, 0.5] {
                            let o = v.map(|x| x * offset);
                            let point = [
                                cap.center.x + c * radii[0] * o[0] - s * radii[1] * o[1],
                                cap.center.y + s * radii[0] * o[0] + c * radii[1] * o[1],
                            ];
                            assert!(
                                exposure(point) > 0.2,
                                "endpoint completion is nonzero on both sides of its center"
                            );
                            assert!(
                                normal[0] * (point[0] - cap.center.x)
                                    + normal[1] * (point[1] - cap.center.y)
                                    > limit
                            );
                        }
                        let mut culled = 0;
                        for coordinate in page_coordinates(PixelRect::full([2048; 2])) {
                            let tile = page_rect(coordinate);
                            let far = [
                                if normal[0] > 0. {
                                    tile.max_x()
                                } else {
                                    tile.min_x()
                                },
                                if normal[1] > 0. {
                                    tile.max_y()
                                } else {
                                    tile.min_y()
                                },
                            ];
                            if normal[0] * (far[0] as f32 - cap.center.x)
                                + normal[1] * (far[1] as f32 - cap.center.y)
                                + normal[0].abs()
                                + normal[1].abs()
                                > limit
                            {
                                continue;
                            }
                            culled += 1;
                            for y in [tile.min_y(), tile.max_y()] {
                                for x in [tile.min_x(), tile.max_x()] {
                                    let delta = [x as f32 - cap.center.x, y as f32 - cap.center.y];
                                    let o = [
                                        metric[0] * delta[0] + metric[1] * delta[1],
                                        metric[2] * delta[0] + metric[3] * delta[1],
                                    ];
                                    assert!(
                                        o[0] * v[0] + o[1] * v[1] <= -1.,
                                        "all tile corners lie beyond the unit contact's tangent"
                                    );
                                    assert_eq!(exposure([x as f32, y as f32]), 0.);
                                }
                            }
                        }
                        assert!(culled > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn revisited_tiles_keep_only_the_contacts_that_touch_them() {
        let dabs = [64., 832., 64.].map(|x| Dab {
            center: layer_core::Point { x, y: 64. }, radii: [20.; 2], rotation: [1., 0.],
            color_rgba_linear: [1.; 4], flow: 1., hardness: 0.5, texture_sign: [1.; 2],
            material: [0., 0., 1., 0.], motion: [0.; 2], previous: [20., 20., 1., 0.],
            contact: [1., 0., 2., 7.], previous_contact: [1., 0., 1., 7.],
        });
        for contact in [Some(layer_core::BrushContact::default()), Some(layer_core::BrushContact {
            bristles: Some(Default::default()), ..Default::default()
        })] {
            let mut style = crate::tests::test_style(BrushExecution::Dry);
            style.contact = contact;
            let mut batch = crate::test_support::dab_batch(SourceTarget::Paint(layer_core::PaintHandle::from_index(1)), style, PixelRect::full([1024, 256]).to_rect());
            batch.first_dab = 7;
            batch.dab_count = dabs.len() as u32;
            let tiles = plan(&batch, &dabs, [1024, 256]);
            assert_eq!(tiles.len(), 2);
            assert_eq!(tiles[0].coordinate, [0, 0]);
            assert_eq!(tiles[0].indices, [7, 9]);
            assert!(tiles[1].indices.is_empty());
            assert_eq!(tiles[1].dabs, 8..9);
        }
        let stamp_style = crate::tests::test_style(BrushExecution::Dry);
        assert!(stamp_style.is_stamp());
        let binned = crate::stamp::binning::bin_dabs(
            &stamp_style,
            &dabs,
            [1024, 256],
            crate::stamp::binning::TipMetrics { side: 1, coverage: &[1.0], bounds: &[] },
            Default::default(),
            crate::stamp::pool::StorageMode::Scalar,
            0.0,
            [1.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 1.0],
            [1, 1],
            None,
        );
        let left = binned.touched_slots.iter().filter(|s| s[0] < 4).count();
        let right = binned.touched_slots.iter().filter(|s| s[0] >= 12).count();
        assert!(left > 0 && right > 0);
        assert!(binned.touched_slots.iter().all(|s| s[0] < 4 || s[0] >= 12));
    }

    #[test]
    fn persistent_paint_plans_no_page_under_dabs_that_feed_no_paint() {
        use layer_core::DefaultBrushPreset as Preset;
        let paint = SourceTarget::Paint(layer_core::PaintHandle::from_index(1));
        let at = |x: f32, alpha: f32, flow: f32| Dab {
            center: layer_core::Point { x, y: 64. }, radii: [20.; 2], previous: [20., 20., 1., 0.], flow,
            ..crate::layer_tests::dab([0.2, 0.4, 0.6, alpha])
        };
        let batch = |style: &layer_render::DabStyle, count: u32| DabBatch {
            first_dab: 7, dab_count: count, stroke_end: false,
            ..crate::test_support::dab_batch(paint, style.clone(), PixelRect::full([1024, 256]).to_rect())
        };
        let pages = |batch: &DabBatch, dabs: &[Dab]| plan(batch, dabs, [1024, 256]).iter().map(|tile| tile.coordinate).collect::<Vec<_>>();
        let unfed = [at(64., 0., 1.), at(64., 1., 0.), at(64., -0., 1.)];
        let fed = at(832., 1., 1.);
        let mut dry = crate::tests::test_style(BrushExecution::Dry);
        dry.contact = Some(Default::default());
        let selected = layer_core::Selection::polygon([[0., 0.], [512., 0.], [512., 256.], [0., 256.]].map(|[x, y]| layer_core::Point { x, y }).to_vec()).unwrap();
        for style in [Preset::GPen, Preset::Pencil, Preset::PastelBlock].map(crate::layer_tests::preset_style)
            .into_iter().chain([dry.clone(), layer_render::DabStyle { opacity: 0.4, ..dry.clone() },
                layer_render::DabStyle { selection: Some(Arc::new(selected.clone())), ..dry.clone() }]) {
            for dab in unfed {
                assert!(pages(&batch(&style, 1), &[dab]).is_empty(), "{style:?} {dab:?}");
            }
            assert_eq!(pages(&batch(&style, 1), &[fed]), [[3, 0]], "{style:?}");
            let tiles = plan(&batch(&style, 4), &[unfed[0], fed, Dab { center: fed.center, ..unfed[1] }, fed], [1024, 256]);
            assert_eq!(tiles.iter().map(|tile| (tile.coordinate, tile.dabs.clone(), tile.indices.clone())).collect::<Vec<_>>(), [([3, 0], 8..11, vec![8, 10])], "{style:?}");
        }
        let stamp_dry = crate::tests::test_style(BrushExecution::Dry);
        let doc = layer_core::Document::new(layer_core::PortableId::random(), 1024, 256, layer_core::DocumentNames { paint: "P".into(), paper: "Paper".into() });
        for style in [Preset::Airbrush, Preset::Marker].map(crate::layer_tests::preset_style)
            .into_iter().chain([layer_render::DabStyle::for_brush(&layer_core::stamp_baseline(Preset::Eraser).unwrap(), layer_core::StrokeTool::Eraser), stamp_dry.clone(), layer_render::DabStyle { opacity: 0.4, ..stamp_dry.clone() },
                layer_render::DabStyle { selection: Some(Arc::new(selected)), ..stamp_dry.clone() }]) {
            assert!(style.is_stamp());
            let mut b = batch(&style, 1);
            b.first_dab = 0;
            let packet_tiles = plan_packet(FramePacket {
                dabs: std::slice::from_ref(&fed),
                dab_batches: std::slice::from_ref(&b),
                ..crate::test_support::packet(doc.scene(), [1024, 256])
            }, |_| [1024, 256]).unwrap();
            assert!(packet_tiles[0].is_empty(), "stamp packet bypasses legacy tile planner: {style:?}");
            for dab in unfed {
                assert!(layer_render::stamp_touched_pages(&style, &[dab], [1024, 256], 0).is_empty(), "{style:?} {dab:?}");
            }
            assert_eq!(layer_render::stamp_touched_pages(&style, &[fed], [1024, 256], 0).into_iter().collect::<Vec<_>>(), [[3, 0]], "{style:?}");
        }
        let planned = |batch: DabBatch| unfed.iter().all(|dab| pages(&batch, std::slice::from_ref(dab)) == [[0, 0]]);
        assert!(planned(DabBatch { kind: DabBatchKind::Preview, ..batch(&dry, 1) }));
        assert!(planned(DabBatch { target: SourceTarget::Coverage(layer_core::CoverageHandle::from_index(1)), ..batch(&dry, 1) }));
        for style in [layer_render::DabStyle { mode: DabMode::Erase, ..dry.clone() }, layer_render::DabStyle { alpha_locked: true, ..dry.clone() },
            crate::layer_tests::preset_style(Preset::BristlePaintbrush),
            crate::layer_tests::preset_style(Preset::CloneStamp), crate::layer_tests::preset_style(Preset::DitherBlender)] {
            assert!(planned(batch(&style, 1)), "{style:?}");
        }
        let edged = layer_render::DabStyle { rendering: layer_core::BrushRendering { edge_after_stroke: true, ..dry.rendering }, ..dry.clone() };
        assert!(pages(&batch(&edged, 1), &unfed[..1]).is_empty());
        assert_eq!(pages(&batch(&edged, 1), &[fed]), [[3, 0]]);
        let wet = crate::tests::test_style(BrushExecution::Wet);
        assert_eq!(pages(&batch(&wet, 1), &unfed[..1]).len(), 4);
    }

    #[test]
    fn fan_tiles_keep_every_pixel_the_moving_contact_touches_and_skip_the_rest() {
        let touched = |dab: Dab, p: [f32; 2]| {
            let end = [dab.center.x, dab.center.y];
            let start = [end[0] - dab.motion[0], end[1] - dab.motion[1]];
            (0..=64).any(|step| {
                let t = step as f32 / 64.;
                let mix = |a: f32, b: f32| a + (b - a) * t;
                let normal = [mix(dab.previous[2], dab.rotation[0]), mix(dab.previous[3], dab.rotation[1])];
                let length = normal[0].hypot(normal[1]).max(0.0001);
                let normal = [normal[0] / length, normal[1] / length];
                let q = [p[0] - mix(start[0], end[0]), p[1] - mix(start[1], end[1])];
                let across = (q[1] * normal[0] - q[0] * normal[1]).abs();
                let along = (q[0] * normal[0] + q[1] * normal[1]).abs();
                across <= mix(dab.previous[1], dab.radii[1]).max(0.5) + 1.
                    && along <= mix(dab.previous[0], dab.radii[0]).max(0.5) + 1.
            })
        };
        let mut style = crate::tests::test_style(BrushExecution::Dry);
        style.contact = Some(layer_core::BrushContact {
            bristles: Some(Default::default()),
            ..Default::default()
        });
        let mut seed = 0x2545_f491_u32;
        let mut random = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let (mut kept, mut skipped) = (0, 0);
        for case in 0..60 {
            let angle = random() * std::f32::consts::TAU;
            let turn = if case % 3 == 0 { (random() - 0.5) * 0.6 } else { 0. };
            let travel = if case % 5 == 0 { 0. } else { random() * 400. };
            let heading = random() * std::f32::consts::TAU;
            let dab = Dab {
                center: layer_core::Point { x: 700. + random() * 200., y: 700. + random() * 200. },
                radii: [20. + random() * 120., 50. + random() * 450.],
                rotation: [(angle + turn).cos(), (angle + turn).sin()],
                motion: [heading.cos() * travel, heading.sin() * travel],
                color_rgba_linear: [1.; 4],
                flow: 1.,
                hardness: 1.,
                texture_sign: [1.; 2],
                material: [f32::from(u8::from(case % 3 == 0)), 0., 1., 0.],
                previous: [20. + random() * 120., 50. + random() * 450., angle.cos(), angle.sin()],
                contact: [1., 0., 2., 7.],
                previous_contact: [1., 0., if case % 4 == 0 { 0. } else { 1. }, 7.],
            };
            let batch = DabBatch {
                preview_end: None,
                stroke_id: StrokeId(1),
                target: SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
                kind: DabBatchKind::Persistent,
                stroke_start: false,
                stroke_end: false,
                held_preview: false,
                first_dab: 0,
                dab_count: 1,
                first_stroke_dab: 0,
                style: style.clone(),
                damage: layer_core::Rect {
                    min: layer_core::Point { x: 0., y: 0. },
                    max: layer_core::Point { x: 1600., y: 1600. },
                },
            };
            let mut planned = vec![false; 1600 * 1600];
            for tile in plan(&batch, &[dab], [1600, 1600]) {
                let origin = [tile.coordinate[0] * PAGE_SIZE, tile.coordinate[1] * PAGE_SIZE];
                for y in origin[1] + tile.local.min_y()..origin[1] + tile.local.max_y() {
                    let row = y as usize * 1600;
                    planned[row + (origin[0] + tile.local.min_x()) as usize..row + (origin[0] + tile.local.max_x()) as usize]
                        .fill(true);
                }
            }
            let reach = dab.radii[0].max(dab.radii[1]).max(dab.previous[0]).max(dab.previous[1]) * 1.5 + 2.;
            let start = [dab.center.x - dab.motion[0], dab.center.y - dab.motion[1]];
            let near = |x: f32, y: f32| {
                x >= dab.center.x.min(start[0]) - reach && x <= dab.center.x.max(start[0]) + reach
                    && y >= dab.center.y.min(start[1]) - reach && y <= dab.center.y.max(start[1]) + reach
            };
            for y in (0..1600).step_by(3) {
                for x in (0..1600).step_by(3) {
                    let covered = planned[y as usize * 1600 + x as usize];
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    if near(p[0], p[1]) && touched(dab, p) {
                        assert!(covered, "case {case}: pixel {x},{y} is outside the planned tiles");
                        kept += 1;
                    } else if !covered {
                        skipped += 1;
                    }
                }
            }
        }
        assert!(kept > 10_000 && skipped > kept * 2, "kept {kept}, skipped {skipped}");
    }

    #[test]
    fn pointwise_edged_contacts_use_sparse_hull_tiles_matching_unedged() {
        let extent = [4248, 2832];
        let paint = SourceTarget::Paint(layer_core::PaintHandle::from_index(1));
        let edged = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::FloodedReedPen);
        assert!(edged.rendering.edge_after_stroke);
        let mut unedged = edged.clone();
        unedged.rendering.edge_after_stroke = false;
        let angle = -0.6f32;
        let (sin, cos) = angle.sin_cos();
        let dabs = [
            Dab {
                center: layer_core::Point { x: 1600., y: 1200. },
                radii: [512., 190.],
                rotation: [cos, sin],
                motion: [280., -200.],
                previous: [512., 190., cos, sin],
                contact: [1.0, 0., 120., 0.],
                previous_contact: [1.0, 0., 0., 0.],
                ..crate::layer_tests::dab([0.05, 0.05, 0.05, 1.])
            },
            Dab {
                center: layer_core::Point { x: 1920., y: 1000. },
                radii: [512., 190.],
                rotation: [cos, sin],
                motion: [320., -200.],
                previous: [512., 190., cos, sin],
                contact: [1.0, 0., 500., 0.],
                previous_contact: [1.0, 0., 120., 0.],
                ..crate::layer_tests::dab([0.05, 0.05, 0.05, 1.])
            },
        ];
        let damage = dabs.iter().fold(layer_core::Rect::EMPTY, |r, d| r.union(d.bounds()));
        let make = |style| DabBatch {
            dab_count: dabs.len() as u32,
            stroke_end: false,
            ..crate::test_support::dab_batch(paint, style, damage)
        };
        let edged_tiles = plan(&make(edged), &dabs, extent);
        let unedged_tiles = plan(&make(unedged), &dabs, extent);
        let rect_pages = page_coordinates(batch_pixel_rect(&make(crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::FloodedReedPen)), extent)).count();
        assert_eq!(edged_tiles.len(), unedged_tiles.len());
        assert!(edged_tiles.len() < rect_pages, "sparse hull tiles ({}) must cull below rect ({rect_pages})", edged_tiles.len());
        for (a, b) in edged_tiles.iter().zip(&unedged_tiles) {
            assert_eq!((a.coordinate, a.local, &a.dabs, &a.indices), (b.coordinate, b.local, &b.dabs, &b.indices));
        }
    }
}
