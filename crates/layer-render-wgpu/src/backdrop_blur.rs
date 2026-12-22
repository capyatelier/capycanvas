use crate::pixel_rect::PixelRect;
use layer_core::{Affine, Point};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
#[cfg(test)]
#[path = "backdrop_blur_tests.rs"]
mod tests;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BackdropRegion {
    pub bounds: [f32; 4],
    pub radii: [f32; 4],
    pub shape: [f32; 4],
    pub contrast: [f32; 4],
    pub contrast_options: [f32; 4],
    pub probe: [f32; 4],
    pub clip_rect: [f32; 4],
    pub clip_radii: [f32; 4],
    pub clip_shape: [u32; 4],
    pub mesh_id: u64,
}

const _: () = assert!(std::mem::offset_of!(BackdropRegion, mesh_id) == 144);

impl BackdropRegion {
    pub fn triangle(points: [f32;6], exterior: u32) -> Self {
        let x=points[0].min(points[2]).min(points[4]);let y=points[1].min(points[3]).min(points[5]);
        Self {bounds:[x,y,points[0].max(points[2]).max(points[4])-x,points[1].max(points[3]).max(points[5])-y],
            radii:[points[0],points[1],points[2],points[3]],shape:[-2.-exterior.min(7) as f32/8.,1.,points[4],points[5]],..Default::default()}
    }
    pub const CIRCULAR: [f32; 4] = [2., 1., 0., 0.];
    pub const SQUIRCLE: [f32; 4] = [4., 1., 0., 0.];
    pub const SUPERELLIPSE_KIND: f32 = -1.125;
    pub const RAIL_KIND: f32 = -1.5;
    pub const CLIP_SQUIRCLE: u32 = 0;
    pub const CLIP_SUPERELLIPSE: u32 = 2;

    pub fn superellipse(bounds: [f32; 4]) -> Self {
        Self { bounds, shape: [Self::SUPERELLIPSE_KIND, 1., 0., 0.], ..Default::default() }
    }

    pub fn rail(
        bounds: [f32; 4],
        center_x_dp: f32,
        travel_y_dp: [f32; 2],
        thumb_y_dp: f32,
        rail_scale: f32,
        px_per_dp: f32,
        tapered: bool,
    ) -> Self {
        Self {
            bounds,
            radii: [center_x_dp, travel_y_dp[0], travel_y_dp[1], thumb_y_dp],
            shape: [Self::RAIL_KIND, 1., rail_scale, px_per_dp],
            contrast: [f32::from(tapered), 0., 0., 0.],
            ..Default::default()
        }
    }

    pub fn color_bubble(center: [f32; 2], radius: f32, arc_radius: f32, cap: f32, angle: f32) -> Self {
        let half_width = radius.max(arc_radius * angle.cos() + cap);
        Self { bounds: [center[0] - half_width, center[1] - radius, half_width * 2., radius + arc_radius + cap],
            radii: [radius, arc_radius, cap, angle], shape: [-1., 1., 0., 1.], ..Default::default() }
    }

    pub fn arc(center: [f32; 2], radius: f32, band: f32, start: f32, sweep: f32) -> Self {
        let (start, sweep) = if sweep < 0. { (start + sweep, -sweep) } else { (start, sweep) };
        let point = |a: f32| [center[0] + radius * a.cos(), center[1] + radius * a.sin()];
        let quarters = (0..8).map(|k| k as f32 * std::f32::consts::FRAC_PI_2).filter(|a| (a - start).rem_euclid(std::f32::consts::TAU) <= sweep);
        let points: Vec<_> = [start, start + sweep].into_iter().chain(quarters).map(point).collect();
        let half = band * 0.5;
        let [x0, y0] = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f32::MAX, f32::min) - half);
        let [x1, y1] = [0, 1].map(|i| points.iter().map(|p| p[i]).fold(f32::MIN, f32::max) + half);
        Self { bounds: [x0, y0, x1 - x0, y1 - y0], radii: [center[0], center[1], radius, half], shape: [0., 1., start, sweep], ..Default::default() }
    }

    pub fn with_round_caps(self, round_caps: bool) -> Self {
        if !self.is_arc() { return self; }
        let [_, strength, start, sweep] = self.shape;
        Self { shape: [if round_caps { 0. } else { -0.5 }, strength, start, sweep], ..self }
    }

    pub fn with_strength(self, strength: f32) -> Self {
        let [kind, _, a, b] = self.shape;
        Self { shape: [kind, strength.clamp(0., 1.), a, b], ..self }
    }

    pub fn with_contrast(self, contrast: [f32; 4], contrast_options: [f32; 4]) -> Self {
        Self { contrast, contrast_options, ..self }
    }

    pub fn with_probe(self, probe: [f32; 4]) -> Self { Self { probe, ..self } }
    pub fn with_clip(self, clip_rect: [f32; 4], clip_radii: [f32; 4]) -> Self { Self { clip_rect, clip_radii, ..self } }
    pub fn with_clip_shape(self, clip_shape: u32) -> Self { Self { clip_shape: [clip_shape, 0, 0, 0], ..self } }
    pub fn with_mesh_id(self, mesh_id: u64) -> Self { Self { mesh_id, ..self } }

    fn has_contrast(&self) -> bool { self.shape[0] != -1. && !self.is_rail() && self.contrast_options[1] > 0. }
    fn probes(&self) -> bool { self.has_contrast() && self.contrast[3] != 0. && self.contrast_options[1] < 1.5 }
    fn surround_step(&self) -> bool { self.has_contrast() && is_surround_step(self.contrast_options) }
    fn is_arc(&self) -> bool { self.shape[0] > -0.75 && self.shape[0] < 0.5 }
    pub(crate) fn is_rail(&self) -> bool { self.shape[0] > -1.75 && self.shape[0] < -1.25 }
    fn has_clip(&self) -> bool { self.clip_rect[2] > 0. && self.clip_rect[3] > 0. }
    fn clipped(&self, area: PixelRect, extent: [u32; 2]) -> PixelRect {
        if self.has_clip() { area.intersect(rect_to_pixels(self.clip_rect, extent, 0.)) } else { area }
    }
    fn probe_rect(&self) -> [f32; 4] { if self.probe[2] > 0. && self.probe[3] > 0. { self.probe } else { self.bounds } }

    pub fn rounded(bounds: [f32; 4], radii: [f32; 4], shape: [f32; 4]) -> Self {
        let [_, _, w, h] = bounds;
        let [tl, tr, br, bl] = radii.map(f32::abs);
        let factor = [w / (tl + tr), w / (bl + br), h / (tl + bl), h / (tr + br)]
            .into_iter()
            .filter(|f| f.is_finite())
            .fold(1f32, f32::min);
        Self { bounds, radii: radii.map(|r| r * factor), shape, ..Default::default() }
    }

    pub(crate) fn rotated(self, turns: u32, [width, height]: [f32; 2]) -> Self {
        let rot_pt = |x, y| match turns { 1 => [height - y, x], 2 => [width - x, height - y], 3 => [y, width - x], _ => [x, y] };
        let rot_rect = |[x, y, w, h]: [f32; 4]| match turns {
            1 => [height - y - h, x, h, w], 2 => [width - x - w, height - y - h, w, h], 3 => [y, width - x - w, h, w], _ => [x, y, w, h],
        };
        let rot_radii = |r: [f32; 4]| std::array::from_fn(|i| r[(i + 4 - turns as usize) % 4]);
        let probe = if self.probe[2] > 0. && self.probe[3] > 0. { rot_rect(self.probe) } else { self.probe };
        let (clip_rect, clip_radii) = if self.has_clip() { (rot_rect(self.clip_rect), rot_radii(self.clip_radii)) } else { (self.clip_rect, self.clip_radii) };
        if self.shape[0] <= -2. {
            let (a, b, c) = (rot_pt(self.radii[0], self.radii[1]), rot_pt(self.radii[2], self.radii[3]), rot_pt(self.shape[2], self.shape[3]));
            let base = Self::triangle([a[0], a[1], b[0], b[1], c[0], c[1]], ((-self.shape[0] - 2.) * 8.).round() as u32);
            return Self { shape: [base.shape[0], self.shape[1], base.shape[2], base.shape[3]], probe, clip_rect, clip_radii, clip_shape: self.clip_shape, ..base }
                .with_contrast(self.contrast, self.contrast_options).with_mesh_id(self.mesh_id);
        }
        let bounds = rot_rect(self.bounds);
        if self.shape[0] == -1. {
            let [x, y] = [self.shape[2], self.shape[3]];
            let axis = match turns { 1 => [-y, x], 2 => [-x, -y], 3 => [y, -x], _ => [x, y] };
            return Self { bounds, shape: [-1., self.shape[1], axis[0], axis[1]], probe, clip_rect, clip_radii, ..self };
        }
        if self.is_rail() {
            return Self { bounds, probe, clip_rect, clip_radii, ..self };
        }
        if self.is_arc() {
            let [cx, cy, radius, half] = self.radii;
            let [x, y] = rot_pt(cx, cy);
            let [kind, strength, start, sweep] = self.shape;
            return Self { bounds, radii: [x, y, radius, half], shape: [kind, strength, start + turns as f32 * std::f32::consts::FRAC_PI_2, sweep], probe, clip_rect, clip_radii, ..self };
        }
        Self { bounds, radii: rot_radii(self.radii), probe, clip_rect, clip_radii, ..self }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Edge {
    region: BackdropRegion,
    area: [f32; 4],
}

const fn vattr(shader_location: u32, offset: usize) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x4, offset: offset as u64, shader_location }
}

const fn vattr_u32(shader_location: u32, offset: usize) -> wgpu::VertexAttribute {
    wgpu::VertexAttribute { format: wgpu::VertexFormat::Uint32, offset: offset as u64, shader_location }
}

const EDGE_ATTRS: [wgpu::VertexAttribute; 10] = [
    vattr(0, 0), vattr(1, 16), vattr(2, 32), vattr(3, 48), vattr(4, 64), vattr(5, 80), vattr(6, 96), vattr(7, 112),
    vattr_u32(8, std::mem::offset_of!(BackdropRegion, clip_shape)),
    vattr(9, std::mem::offset_of!(Edge, area)),
];

const FALLBACK_ATTRS: [wgpu::VertexAttribute; 11] = [
    vattr(0, 0), vattr(1, 16), vattr(2, 32), vattr(3, 48), vattr(4, 64), vattr(5, 80), vattr(6, 96), vattr(7, 112),
    vattr_u32(8, std::mem::offset_of!(BackdropRegion, clip_shape)),
    vattr(9, std::mem::offset_of!(Fallback, color)), vattr(10, std::mem::offset_of!(Fallback, target)),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BackdropBlurStyle {
    pub levels: u32,
    pub offset: f32,
}

impl Default for BackdropBlurStyle {
    fn default() -> Self {
        Self { levels: 3, offset: 3.4 }
    }
}

impl BackdropBlurStyle {
    pub(crate) fn reach(self) -> u32 {
        let levels = self.levels as f32;
        let down = (0.5 * self.offset + 1.) * (levels.exp2() - 4.);
        let up = (self.offset + 1.) * ((levels + 1.).exp2() - 8.);
        (12. + down + up).ceil() as u32
    }

    pub(crate) fn margin(self) -> u32 {
        let levels = self.levels as f32;
        let down = (0.5 * self.offset + 0.5) * (levels.exp2() - 4.);
        let up = (self.offset + 0.5) * ((levels + 1.).exp2() - 8.);
        let align = 1u32 << self.levels;
        ((down + up).ceil().max(0.) as u32).next_multiple_of(align)
    }

    pub fn blur_half_width(self) -> f32 {
        let mut var = 4.0f32;
        for shift in 3..=self.levels {
            let h = 0.5 * self.offset * (1u32 << (shift - 1)) as f32;
            var += 0.5 * h * h;
        }
        for shift in 2..self.levels {
            let h = 0.5 * self.offset * (1u32 << (shift + 1)) as f32;
            var += (4.0 / 3.0) * h * h;
        }
        (1.88 * var.sqrt()).max(1.0)
    }
}

pub(crate) fn paper_coverage_axes(document: Affine, doc_extent: [u32; 2], blur_half_width: f32) -> [[f32; 4]; 2] {
    if doc_extent[0] == 0 || doc_extent[1] == 0 || !blur_half_width.is_finite() || blur_half_width <= 0.0 {
        return [[0.0; 4]; 2];
    }
    let [a, b, c, d, tx, ty] = document.0.map(f64::from);
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-12 {
        return [[0.0; 4]; 2];
    }
    let inv = 1.0 / det;
    let [ia, ib, ic, id] = [d * inv, -b * inv, -c * inv, a * inv];
    let itx = -(ia * tx + ic * ty);
    let ity = -(ib * tx + id * ty);
    let inv_w = 1.0 / (2.0 * f64::from(blur_half_width));
    let axis = |nx: f64, ny: f64, t: f64, side: u32| -> [f32; 4] {
        let g = nx.hypot(ny);
        if !g.is_finite() || g <= 1e-12 {
            return [0.0; 4];
        }
        let scale = inv_w / g;
        let half = 0.5 * f64::from(side);
        [(nx * scale) as f32, (ny * scale) as f32, ((t - half) * scale) as f32, (half * scale) as f32]
    };
    [axis(ia, ic, itx, doc_extent[0]), axis(ib, id, ity, doc_extent[1])]
}

const BODY_LAYERS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteriorFill {
    body: Option<usize>,
    strength: f32,
    order: usize,
}

type ContrastRule = [[f32; 4]; 2];

fn is_surround_step(options: [f32; 4]) -> bool {
    options[1] > 2.5 && options[1] < 3.5
}

fn still_rules_by_area(regions: &[BackdropRegion]) -> Vec<ContrastRule> {
    let mut areas: Vec<(ContrastRule, f32)> = Vec::new();
    for region in regions.iter().filter(|region| region.has_contrast() && !region.probes()) {
        let rule = [region.contrast, region.contrast_options];
        let area = region.bounds[2] * region.bounds[3];
        match areas.iter_mut().find(|(known, _)| *known == rule) {
            Some((_, total)) => *total += area,
            None => areas.push((rule, area)),
        }
    }
    areas.sort_by(|a, b| b.1.total_cmp(&a.1));
    areas.into_iter().take(BODY_LAYERS).map(|(rule, _)| rule).collect()
}

fn assign_body_slots(slots: &mut [Option<ContrastRule>; BODY_LAYERS], regions: &mut [BackdropRegion], admit: bool) -> [bool; BODY_LAYERS] {
    let mut entered = [false; BODY_LAYERS];
    if admit {
        let admitted = still_rules_by_area(regions);
        for slot in slots.iter_mut().filter(|slot| slot.is_some_and(|rule| !admitted.contains(&rule))) {
            *slot = None;
        }
        for rule in admitted {
            if !slots.contains(&Some(rule)) && let Some(free) = slots.iter().position(Option::is_none) {
                slots[free] = Some(rule);
                entered[free] = true;
            }
        }
    }
    for region in regions.iter_mut() {
        if let Some(slot) = slots.iter().position(|slot| *slot == Some([region.contrast, region.contrast_options])) {
            region.contrast_options[1] = 4. + slot as f32;
        }
    }
    entered
}

fn contains(outer: PixelRect, inner: PixelRect) -> bool {
    outer.intersect(inner) == inner
}

fn merge(rects: &mut Vec<PixelRect>, mut rect: PixelRect) {
    while let Some(i) = rects.iter().position(|r| !r.intersect(rect).is_empty()) {
        rect = rect.union(rects.swap_remove(i));
    }
    rects.push(rect);
}

const PASS_STRIDE: u64 = 512;
const PASS_SIZE: u64 = 368;
const QUARTER_PASS_BASE: u32 = 10;
const QUARTER_PASS_CENTER: u32 = QUARTER_PASS_BASE + 4;
const PASS_SLOTS: u64 = 20;
const REPROJECTION_OFFSET: u64 = 32;
const PAPER_AXES_OFFSET: u64 = 160;
const HELD_PAPER_OFFSET: u64 = 224;
pub(crate) const MAX_HELD_PAPERS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct HeldPaperLayer {
    pub document_to_surface: [f32; 6],
    pub document_extent: [u32; 2],
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct HeldPaper {
    pub layers: [HeldPaperLayer; MAX_HELD_PAPERS],
    pub count: usize,
}

impl HeldPaper {
    pub(crate) fn scaled(layers: &[HeldPaperLayer], alpha: f32) -> Option<Self> {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha <= 0.0 || layers.is_empty() {
            return None;
        }
        let mut out = Self::default();
        for layer in layers.iter().take(MAX_HELD_PAPERS) {
            let weight = layer.weight * alpha;
            if weight > 0.0 {
                out.layers[out.count] = HeldPaperLayer { weight, ..*layer };
                out.count += 1;
            }
        }
        (out.count > 0).then_some(out)
    }
}
const SLACK: u32 = 96;
const MOTION_SLACK: u32 = 48;
const REFRESH_FRAMES: u32 = 4;

fn rect_to_pixels([x, y, w, h]: [f32; 4], extent: [u32; 2], pad: f32) -> PixelRect {
    let clamp = |v: f32, max: u32| v.clamp(0., max as f32) as u32;
    PixelRect::new(clamp(x.floor() - pad, extent[0]), clamp(y.floor() - pad, extent[1]),
        clamp((x + w).ceil() + pad, extent[0]), clamp((y + h).ceil() + pad, extent[1]))
}

fn repaint_changed_glass(drawn: &[(BackdropRegion, PixelRect)], extent: [u32; 2], cached: &[PixelRect], changed: &[PixelRect], repaint: &mut Vec<PixelRect>) {
    for bounds in cached {
        repaint.extend(changed.iter().map(|c| c.intersect(*bounds)).filter(|r| !r.is_empty()));
    }
    for (region, bounds) in drawn.iter().filter(|(region, b)| region.probes() && cached.iter().any(|c| contains(*c, *b))) {
        let probe = rect_to_pixels(region.probe_rect(), extent, 0.);
        if changed.iter().any(|c| !c.intersect(*bounds).is_empty() || !c.intersect(probe).is_empty()) && !repaint.contains(bounds) {
            repaint.push(*bounds);
        }
    }
}

fn region_groups(items: &[(BackdropRegion, PixelRect)]) -> Vec<(usize, usize, PixelRect)> {
    let (mut groups, mut i) = (Vec::new(), 0);
    while i < items.len() {
        let (mesh, start, mut union) = (items[i].0.mesh_id, i, items[i].1);
        i += 1;
        while mesh != 0 && i < items.len() && items[i].0.mesh_id == mesh {
            union = union.union(items[i].1);
            i += 1;
        }
        groups.push((start, i, union));
    }
    groups
}

fn repaint_changed_regions(old: &[(BackdropRegion, PixelRect)], new: &[(BackdropRegion, PixelRect)], repaint: &mut Vec<PixelRect>) {
    let old_groups = region_groups(old);
    let new_groups = region_groups(new);
    let mut taken = vec![false; old_groups.len()];
    let matched: Vec<_> = new_groups.iter().map(|&(ns, ne, _)| {
        let found = old_groups.iter().enumerate().find(|&(index, &(os, oe, _))| !taken[index] && old[os..oe] == new[ns..ne]).map(|(index, _)| index);
        if let Some(index) = found { taken[index] = true; }
        found
    }).collect();
    let removed = old_groups.iter().zip(&taken).filter(|(_, taken)| !**taken).map(|((_, _, b), _)| *b);
    let added = new_groups.iter().zip(&matched).filter(|(_, was)| was.is_none()).map(|((_, _, b), _)| *b);
    let kept: Vec<_> = new_groups.iter().zip(&matched).filter_map(|((_, _, b), was)| was.map(|was| (was, *b))).collect();
    let swapped = kept.iter().enumerate().flat_map(|(index, (was, below))| kept[index + 1..].iter()
        .filter(move |(other, _)| other < was).map(move |(_, above)| below.intersect(*above)));
    for bounds in removed.chain(added).chain(swapped.filter(|r| !r.is_empty())) {
        if !repaint.contains(&bounds) {
            repaint.push(bounds);
        }
    }
}

fn surface_rotation(turns: u32, [width, height]: [f32; 2]) -> Affine {
    match turns {
        1 => Affine([0., 1., -1., 0., height, 0.]),
        2 => Affine([-1., 0., 0., -1., width, height]),
        3 => Affine([0., -1., 1., 0., 0., width]),
        _ => Affine::IDENTITY,
    }
}

fn rot_rect([x, y, w, h]: [f32; 4], turns: u32, [width, height]: [f32; 2]) -> [f32; 4] {
    match turns % 4 {
        1 => [height - y - h, x, h, w],
        2 => [width - x - w, height - y - h, w, h],
        3 => [y, width - x - w, h, w],
        _ => [x, y, w, h],
    }
}

#[derive(Clone, Debug)]
pub(crate) struct RailDrawGroup {
    pub(crate) quads: Vec<(BackdropRegion, [f32; 4])>,
    pub(crate) order: usize,
}

pub(crate) fn compute_rail_groups(
    regions: &[BackdropRegion],
    logical: [u32; 2],
    turns: u32,
) -> Vec<RailDrawGroup> {
    if logical[0] == 0 || logical[1] == 0 {
        return Vec::new();
    }
    let size = logical.map(|v| v as f32);
    let turns = turns % 4;
    let mut raw_groups: Vec<RailDrawGroup> = Vec::new();
    let mut last_rail_idx: Option<usize> = None;
    for (idx, r) in regions.iter().enumerate() {
        if !r.is_rail() || r.shape[1] <= 0. {
            continue;
        }
        let mut x0 = r.bounds[0].clamp(0., size[0]);
        let mut y0 = r.bounds[1].clamp(0., size[1]);
        let mut x1 = (r.bounds[0] + r.bounds[2]).clamp(0., size[0]);
        let mut y1 = (r.bounds[1] + r.bounds[3]).clamp(0., size[1]);
        if r.has_clip() {
            x0 = x0.max(r.clip_rect[0]);
            y0 = y0.max(r.clip_rect[1]);
            x1 = x1.min(r.clip_rect[0] + r.clip_rect[2]);
            y1 = y1.min(r.clip_rect[1] + r.clip_rect[3]);
        }
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let adjacent = last_rail_idx.is_some_and(|prev| {
            !regions[prev + 1..idx].iter().any(|other| !other.is_rail() && other.shape[1] > 0.)
        });
        let push_to_last = adjacent
            && raw_groups
                .last()
                .is_some_and(|g| g.quads.len() < 2 && g.quads[0].0.mesh_id == r.mesh_id);
        if push_to_last {
            let last = raw_groups.last_mut().unwrap();
            last.order = idx;
            last.quads.push((*r, [x0, y0, x1, y1]));
        } else {
            raw_groups.push(RailDrawGroup { quads: vec![(*r, [x0, y0, x1, y1])], order: idx });
        }
        last_rail_idx = Some(idx);
    }
    raw_groups
        .into_iter()
        .filter_map(|RailDrawGroup { mut quads, order }| {
            if quads.len() == 2 {
                let (q0, q1) = (quads[0].1, quads[1].1);
                let overlap = q0[0] < q1[2] && q1[0] < q0[2] && q0[1] < q1[3] && q1[1] < q0[3];
                if overlap {
                    let (top_i, bot_i) = if quads[0].0.radii[1] <= quads[1].0.radii[1] { (0, 1) } else { (1, 0) };
                    let (top, bot) = (quads[top_i].0, quads[bot_i].0);
                    let half_along = layer_render::BRUSH_THUMB_SHAPE.along * 0.5;
                    let top_bot_dp = top.radii[2].max(top.radii[3]) + half_along * top.shape[2];
                    let bot_top_dp = bot.radii[1].min(bot.radii[3]) - half_along * bot.shape[2];
                    let gap_y = bot_top_dp - top_bot_dp;

                    let (left_i, right_i) = if quads[0].0.radii[0] <= quads[1].0.radii[0] { (0, 1) } else { (1, 0) };
                    let (left, right) = (quads[left_i].0, quads[right_i].0);
                    let half_across = layer_render::BRUSH_THUMB_SHAPE.across * 0.5;
                    let left_right_dp = left.radii[0] + half_across * left.shape[2];
                    let right_left_dp = right.radii[0] - half_across * right.shape[2];
                    let gap_x = right_left_dp - left_right_dp;

                    if gap_x > gap_y {
                        let mid_x = (0.5 * (left_right_dp + right_left_dp) * left.shape[3]).round().clamp(0., size[0]);
                        quads[left_i].1[2] = quads[left_i].1[2].min(mid_x);
                        quads[right_i].1[0] = quads[right_i].1[0].max(mid_x);
                    } else {
                        let mid_y = (0.5 * (top_bot_dp + bot_top_dp) * top.shape[3]).round().clamp(0., size[1]);
                        quads[top_i].1[3] = quads[top_i].1[3].min(mid_y);
                        quads[bot_i].1[1] = quads[bot_i].1[1].max(mid_y);
                    }
                }
            }
            let quads: Vec<(BackdropRegion, [f32; 4])> = quads
                .into_iter()
                .filter(|&(_, [x0, y0, x1, y1])| x1 > x0 && y1 > y0)
                .map(|(r, [x0, y0, x1, y1])| {
                    let quad = rot_rect([x0, y0, x1 - x0, y1 - y0], turns, size);
                    (r.rotated(turns, size), quad)
                })
                .collect();
            (!quads.is_empty()).then_some(RailDrawGroup { quads, order })
        })
        .collect()
}

pub(crate) const RAIL_REFRACTION_MAX_PULL_DP: f32 = 16.4;

pub(crate) fn rail_strip_margin_dp(max_pull_dp: f32) -> f32 {
    (max_pull_dp - 2.0 * (8.0 * 40.0 / 36.0)).max(0.0) + 1.0
}

pub(crate) fn compute_rail_strip_rect(
    rail_groups: &[RailDrawGroup],
    logical: [u32; 2],
    extent: [u32; 2],
    turns: u32,
    max_pull_dp: f32,
) -> Option<(PixelRect, f32)> {
    if rail_groups.is_empty() || logical[0] == 0 || logical[1] == 0 || extent[0] == 0 || extent[1] == 0 {
        return None;
    }
    let size = logical.map(|v| v as f32);
    let turns = turns % 4;
    let margin_dp = rail_strip_margin_dp(max_pull_dp);
    let mut union = PixelRect::EMPTY;
    let mut max_scale = 0.0f32;
    for &(region, quad) in rail_groups.iter().flat_map(|g| g.quads.iter()) {
        union = union.union(rect_to_pixels(quad, extent, 0.));
        let sc = region.shape[2];
        let px_per_dp = region.shape[3].max(0.1);
        max_scale = max_scale.max(px_per_dp);
        let [cx, ty0, ty1, thumb_y] = region.radii;
        let thumb_half_x = layer_render::BRUSH_THUMB_SHAPE.across * 0.5 * sc;
        let thumb_half_y = layer_render::BRUSH_THUMB_SHAPE.along * 0.5 * sc;
        let x0 = ((cx - thumb_half_x - margin_dp) * px_per_dp).clamp(0., size[0]);
        let y0 = ((ty0.min(thumb_y) - thumb_half_y - margin_dp) * px_per_dp).clamp(0., size[1]);
        let x1 = ((cx + thumb_half_x + margin_dp) * px_per_dp).clamp(0., size[0]);
        let y1 = ((ty1.max(thumb_y) + thumb_half_y + margin_dp) * px_per_dp).clamp(0., size[1]);
        if x1 > x0 && y1 > y0 {
            let pull_quad = rot_rect([x0, y0, x1 - x0, y1 - y0], turns, size);
            union = union.union(rect_to_pixels(pull_quad, extent, 0.));
        }
    }
    (!union.is_empty()).then_some((union, max_scale.max(0.1)))
}

pub(crate) const fn rail_thumb_shape_uniform() -> [f32; 4] {
    let shape = layer_render::BRUSH_THUMB_SHAPE;
    let [half_across, half_along] = shape.half_extents();
    [half_across, half_along, shape.corner_radius, shape.exponent]
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RailGlassUniform {
    pub(crate) params0: [f32; 4],
    pub(crate) params1: [f32; 4],
    pub(crate) strip: [f32; 4],
    pub(crate) blur_map: [f32; 4],
    pub(crate) rail0: [f32; 4],
    pub(crate) rail1: [f32; 4],
    pub(crate) meta0: [f32; 4],
    pub(crate) meta1: [f32; 4],
    pub(crate) clip_rect0: [f32; 4],
    pub(crate) clip_radii0: [f32; 4],
    pub(crate) clip_rect1: [f32; 4],
    pub(crate) clip_radii1: [f32; 4],
    pub(crate) quad0: [f32; 4],
    pub(crate) quad1: [f32; 4],
    pub(crate) thumb_shape: [f32; 4],
    pub(crate) clip_shapes: [u32; 4],
}

fn build_rail_pair_uniform(
    pair: &[(BackdropRegion, [f32; 4])],
    extent: [u32; 2],
    turns: u32,
    valid_strip: PixelRect,
    sharp_size: [u32; 2],
    quarter: [u32; 2],
) -> RailGlassUniform {
    let count = pair.len().min(2);
    let (r0, q0) = pair[0];
    let (r1, q1) = if count > 1 { pair[1] } else { (BackdropRegion::default(), [0.; 4]) };
    RailGlassUniform {
        params0: [
            1. / extent[0].max(1) as f32,
            1. / extent[1].max(1) as f32,
            r0.shape[3].max(0.1),
            turns as f32,
        ],
        params1: [extent[0] as f32, extent[1] as f32, count as f32, 0.],
        strip: [
            valid_strip.min_x() as f32,
            valid_strip.min_y() as f32,
            valid_strip.width() as f32,
            valid_strip.height() as f32,
        ],
        blur_map: [
            1. / sharp_size[0].max(1) as f32,
            1. / sharp_size[1].max(1) as f32,
            0.25 / quarter[0].max(1) as f32,
            0.25 / quarter[1].max(1) as f32,
        ],
        rail0: r0.radii,
        rail1: r1.radii,
        meta0: [r0.shape[2], r0.contrast[0], r0.shape[1], 0.],
        meta1: [r1.shape[2], r1.contrast[0], r1.shape[1], 0.],
        clip_rect0: r0.clip_rect,
        clip_radii0: r0.clip_radii,
        clip_rect1: r1.clip_rect,
        clip_radii1: r1.clip_radii,
        quad0: q0,
        quad1: q1,
        thumb_shape: rail_thumb_shape_uniform(),
        clip_shapes: [r0.clip_shape[0], r1.clip_shape[0], 0, 0],
    }
}

pub(crate) fn build_rail_uniforms(
    rail_groups: &[RailDrawGroup],
    extent: [u32; 2],
    turns: u32,
    valid_strip: PixelRect,
    sharp_size: [u32; 2],
    quarter: [u32; 2],
) -> Vec<RailGlassUniform> {
    rail_groups
        .iter()
        .filter(|g| !g.quads.is_empty())
        .map(|g| build_rail_pair_uniform(&g.quads, extent, turns, valid_strip, sharp_size, quarter))
        .collect()
}

pub(crate) struct RailUniformCache {
    uploaded: Arc<AtomicBool>,
    data: Vec<RailGlassUniform>,
}

impl Default for RailUniformCache {
    fn default() -> Self { Self::new() }
}

impl RailUniformCache {
    pub(crate) fn new() -> Self {
        Self { uploaded: Arc::new(AtomicBool::new(false)), data: Vec::new() }
    }
    pub(crate) fn clear(&mut self) {
        self.uploaded.store(false, Ordering::Release);
        self.data.clear();
    }
    pub(crate) fn needs_upload(&self, next: &[RailGlassUniform]) -> bool {
        !self.uploaded.load(Ordering::Acquire) || self.data.as_slice() != next
    }
    pub(crate) fn begin_upload(&mut self, next: Vec<RailGlassUniform>) -> Option<crate::submission::CacheWrite> {
        self.data = next;
        let write = crate::submission::CacheWrite::shared(self.uploaded.clone());
        self.uploaded.store(true, Ordering::Release);
        Some(write)
    }
}

pub(crate) struct BlurPlan {
    pub(crate) reprojected: bool,
    pub(crate) reprojection: Affine,
    pub(crate) reproj_changed: bool,
    pub(crate) work: Vec<PixelRect>,
    pub(crate) fresh: Vec<PixelRect>,
    pub(crate) cached: Vec<PixelRect>,
    pub(crate) changed: Vec<PixelRect>,
}

impl BlurPlan {
    fn reprojected(reprojection: Affine, reproj_changed: bool) -> Self {
        Self {
            reprojected: true, reprojection, reproj_changed,
            work: Vec::new(), fresh: Vec::new(), cached: Vec::new(), changed: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(crate) struct BlurPlanner {
    pub(crate) valid: Vec<PixelRect>,
    pub(crate) held: Vec<PixelRect>,
    pub(crate) moving: bool,
    pub(crate) document: Option<Affine>,
    pub(crate) reprojection: Affine,
    pub(crate) age: u32,
}

impl BlurPlanner {
    pub(crate) fn new() -> Self {
        Self { reprojection: Affine::IDENTITY, ..Default::default() }
    }

    pub(crate) fn clear_all(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn covers(&self, extent: [u32; 2], relative: Affine, bounds: &[PixelRect]) -> bool {
        let beyond = MOTION_SLACK as f32;
        let [width, height] = extent.map(|v| v as f32);
        bounds.iter().all(|b| {
            let corners = [[b.min_x(), b.min_y()], [b.max_x(), b.min_y()], [b.min_x(), b.max_y()], [b.max_x(), b.max_y()]]
                .map(|[x, y]| relative.map(Point { x: x as f32, y: y as f32 }));
            let (x0, x1) = corners.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
            let (y0, y1) = corners.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
            let low = |edge: u32| if edge == 0 { -beyond } else { edge as f32 };
            let high = |edge: u32, end: f32| if edge as f32 == end { end + beyond } else { edge as f32 };
            self.valid.iter().any(|v| {
                x0 >= low(v.min_x()) && y0 >= low(v.min_y()) && x1 <= high(v.max_x(), width) && y1 <= high(v.max_y(), height)
            })
        })
    }

    fn work_for(extent: [u32; 2], dirty: &[PixelRect], margin: u32) -> Vec<PixelRect> {
        let mut work: Vec<PixelRect> = Vec::new();
        for rect in dirty {
            let mut area = rect.expand(margin, extent);
            while let Some(i) = work.iter().position(|o| {
                !o.intersect(area).is_empty() && o.union(area).area() <= o.area() + area.area()
            }) {
                area = area.union(work.swap_remove(i));
            }
            work.push(area);
        }
        work
    }

    fn interior(extent: [u32; 2], reach: u32, work: PixelRect) -> PixelRect {
        let [width, height] = extent;
        PixelRect::new(
            if work.min_x() == 0 { 0 } else { work.min_x() + reach },
            if work.min_y() == 0 { 0 } else { work.min_y() + reach },
            if work.max_x() == width { width } else { work.max_x().saturating_sub(reach) },
            if work.max_y() == height { height } else { work.max_y().saturating_sub(reach) },
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn plan(
        &mut self,
        extent: [u32; 2],
        reach: u32,
        document: Affine,
        moved: bool,
        admitted: bool,
        hold: bool,
        axes_changed: bool,
        cached_surround: bool,
        damage: Option<&[PixelRect]>,
        bounds: &[PixelRect],
    ) -> BlurPlan {
        let settled = damage.is_some() && self.document.is_some_and(|d| d != document);
        if damage.is_none() && moved && !admitted
            && let Some(relative) = self
                .document
                .filter(|_| self.age + 1 < REFRESH_FRAMES)
                .and_then(|cached| Some(document.inverse()?.then(cached)))
                .filter(|&relative| self.covers(extent, relative, bounds))
        {
            self.age += 1;
            self.moving = true;
            self.reprojection = relative;
            return BlurPlan::reprojected(relative, true);
        }
        if settled && hold && self.covers(extent, self.reprojection, bounds) {
            return BlurPlan::reprojected(self.reprojection, false);
        }
        let damage = if settled { None } else { damage };
        self.age = 0;
        self.document = Some(document);
        let reproj_changed = self.reprojection != Affine::IDENTITY;
        if reproj_changed {
            self.reprojection = Affine::IDENTITY;
        }
        let damage = match damage {
            None => {
                self.held.clear();
                None
            }
            Some(damage) if hold => {
                for rect in damage {
                    merge(&mut self.held, *rect);
                }
                Some(Vec::new())
            }
            Some(damage) => {
                let mut all = std::mem::take(&mut self.held);
                all.extend_from_slice(damage);
                Some(all)
            }
        };
        let slack = if damage.is_none() && self.moving && !settled {
            MOTION_SLACK
        } else {
            SLACK
        };
        self.moving = moved && damage.is_none();
        let old = if damage.is_some() && !(axes_changed && cached_surround) { std::mem::take(&mut self.valid) } else { Vec::new() };
        let cached_before = |b: &PixelRect| old.iter().any(|v| contains(*v, *b));
        let (local, stale): (Vec<PixelRect>, Vec<PixelRect>) = damage.into_iter().flatten().partition(|d| {
            bounds.iter().any(|b| cached_before(b) && !d.expand(reach, extent).intersect(*b).is_empty())
        });
        let affected: Vec<PixelRect> = local
            .iter()
            .flat_map(|d| bounds.iter().map(move |b| d.expand(reach, extent).intersect(b.expand(2, extent))))
            .filter(|a| !a.is_empty())
            .collect();
        let stale: Vec<PixelRect> = stale.iter().map(|d| d.expand(reach, extent)).collect();
        let mut valid = Vec::with_capacity(old.len());
        for v in &old {
            if stale.iter().any(|d| !d.intersect(*v).is_empty()) {
                valid.extend(bounds.iter().filter(|b| contains(*v, **b)).copied());
            } else {
                valid.push(*v);
            }
        }
        let (cached, fresh): (Vec<PixelRect>, Vec<PixelRect>) = bounds.iter().partition(|b| valid.iter().any(|v| contains(*v, **b)));
        let changed: Vec<PixelRect> = local.iter().map(|d| d.expand(reach, extent)).collect();
        let whole = Self::work_for(extent, &fresh, reach + slack);
        valid.extend(whole.iter().map(|w| Self::interior(extent, reach, *w)).filter(|v| !v.is_empty()));
        valid.dedup();
        self.valid = valid;
        let work: Vec<PixelRect> = whole.into_iter().chain(Self::work_for(extent, &affected, reach)).collect();
        BlurPlan {
            reprojected: false,
            reprojection: self.reprojection,
            reproj_changed,
            work,
            fresh,
            cached,
            changed,
        }
    }
}

#[derive(Default)]
pub(crate) struct RailBlurState {
    pub(crate) camera: Option<Affine>,
    pub(crate) valid: Vec<PixelRect>,
}

impl RailBlurState {
    pub(crate) fn clear(&mut self) {
        self.camera = None;
        self.valid.clear();
    }
}

pub(crate) fn plan_rail_blur(
    state: &mut RailBlurState,
    has_cache: bool,
    extent: [u32; 2],
    reach: u32,
    document: Affine,
    damage: Option<&[PixelRect]>,
    rail_blur_bounds: &[PixelRect],
) -> Vec<PixelRect> {
    if rail_blur_bounds.is_empty() {
        state.clear();
        return Vec::new();
    }
    if let Some(dmg) = damage {
        state.valid.retain(|v| !dmg.iter().any(|d| !d.expand(reach, extent).intersect(*v).is_empty()));
    }
    let needs_refresh = !has_cache
        || state.camera != Some(document)
        || damage.is_none()
        || rail_blur_bounds.iter().any(|b| !state.valid.iter().any(|v| contains(*v, *b)));
    if !needs_refresh {
        return Vec::new();
    }
    let work = BlurPlanner::work_for(extent, rail_blur_bounds, reach);
    state.camera = Some(document);
    state.valid = work.iter().map(|w| BlurPlanner::interior(extent, reach, *w)).filter(|v| !v.is_empty()).collect();
    work
}

const RAIL_UNIFORM_SIZE: u64 = std::mem::size_of::<RailGlassUniform>() as u64;
const RAIL_UNIFORM_STRIDE: u64 = 256;
const _: () = assert!(std::mem::size_of::<RailGlassUniform>() == 256);
const _: () = assert!(RAIL_UNIFORM_SIZE <= RAIL_UNIFORM_STRIDE);

pub(crate) struct Recipes {
    layout: crate::bindings::Layout,
    pub(crate) chrome_layout: crate::bindings::Layout,
    body_layout: crate::bindings::Layout,
    rail_layout: crate::bindings::Layout,
    raw_srgb_views: bool,
    sampler: wgpu::Sampler,
    down: crate::Deferred<wgpu::RenderPipeline>,
    up: crate::Deferred<wgpu::RenderPipeline>,
    fill: crate::Deferred<wgpu::RenderPipeline>,
    fill_faded: crate::Deferred<wgpu::RenderPipeline>,
    fill_quarter: crate::Deferred<wgpu::RenderPipeline>,
    fill_chrome: Option<crate::Deferred<wgpu::RenderPipeline>>,
    chrome_quarter: crate::Deferred<wgpu::RenderPipeline>,
    region: crate::Deferred<wgpu::RenderPipeline>,
    region_quarter: crate::Deferred<wgpu::RenderPipeline>,
    region_contrast: crate::Deferred<wgpu::RenderPipeline>,
    region_contrast_quarter: crate::Deferred<wgpu::RenderPipeline>,
    up_bodies: Option<crate::Deferred<wgpu::RenderPipeline>>,
    fallback: crate::Deferred<wgpu::RenderPipeline>,
    rail_shadow: crate::Deferred<wgpu::RenderPipeline>,
    rail_glass: crate::Deferred<wgpu::RenderPipeline>,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Fallback {
    region: BackdropRegion,
    color: [f32; 4],
    target: [f32; 4],
}

pub(crate) struct BackdropBlur {
    style: BackdropBlurStyle,
    format: wgpu::TextureFormat,
    raw_srgb_views: bool,
    layout: crate::bindings::Layout,
    chrome_layout: crate::bindings::Layout,
    body_layout: crate::bindings::Layout,
    rail_layout: crate::bindings::Layout,
    sampler: wgpu::Sampler,
    down: crate::Deferred<wgpu::RenderPipeline>,
    up: crate::Deferred<wgpu::RenderPipeline>,
    fill: crate::Deferred<wgpu::RenderPipeline>,
    fill_faded: crate::Deferred<wgpu::RenderPipeline>,
    fill_quarter: crate::Deferred<wgpu::RenderPipeline>,
    fill_chrome: Option<crate::Deferred<wgpu::RenderPipeline>>,
    chrome_quarter: crate::Deferred<wgpu::RenderPipeline>,
    region: crate::Deferred<wgpu::RenderPipeline>,
    region_quarter: crate::Deferred<wgpu::RenderPipeline>,
    region_contrast: crate::Deferred<wgpu::RenderPipeline>,
    region_contrast_quarter: crate::Deferred<wgpu::RenderPipeline>,
    up_bodies: Option<crate::Deferred<wgpu::RenderPipeline>>,
    fallback: crate::Deferred<wgpu::RenderPipeline>,
    rail_shadow: crate::Deferred<wgpu::RenderPipeline>,
    rail_glass: crate::Deferred<wgpu::RenderPipeline>,
    uniforms: wgpu::Buffer,
    rail_uniform: wgpu::Buffer,
    rail_uniform_capacity: usize,
    rail_uniform_cache: RailUniformCache,
    passes: Vec<u8>,
    cache: Option<(wgpu::Texture, wgpu::BindGroup)>,
    rail_cache: Option<(wgpu::Texture, wgpu::TextureView)>,
    rail_group: Option<(wgpu::Texture, wgpu::Texture, wgpu::BindGroup)>,
    rail_groups: Vec<RailDrawGroup>,
    body: Option<(Vec<(wgpu::TextureView, wgpu::BindGroup)>, wgpu::BindGroup)>,
    body_rules: [Option<ContrastRule>; BODY_LAYERS],
    chrome_group: Option<(wgpu::Texture, wgpu::BindGroup)>,
    levels: Vec<(wgpu::Texture, wgpu::BindGroup)>,
    extent: [u32; 2],
    logical: [u32; 2],
    turns: u32,
    regions: Vec<BackdropRegion>,
    placed: Vec<BackdropRegion>,
    drawn: Vec<(BackdropRegion, PixelRect)>,
    interiors: Vec<(PixelRect, InteriorFill)>,
    solid: Vec<PixelRect>,
    hold: bool,
    planner: BlurPlanner,
    rail_blur: RailBlurState,
    paper_axes: [[f32; 4]; 2],
    held_paper: [[f32; 4]; 9],
    pending_held_paper: Option<HeldPaper>,
    edge_areas: Vec<(PixelRect, bool, usize)>,
    region_buffer: Option<wgpu::Buffer>,
    uploaded: Arc<AtomicBool>,
    frames: [u64; 2],
}

pub(crate) fn shader_source(format: wgpu::TextureFormat, color: crate::SdrSurfaceColor) -> String {
    let output_8bit = matches!(
        format,
        wgpu::TextureFormat::Rgba8Unorm
            | wgpu::TextureFormat::Bgra8Unorm
            | wgpu::TextureFormat::Rgba8UnormSrgb
            | wgpu::TextureFormat::Bgra8UnormSrgb
    );
    let output_p3 = color == crate::SdrSurfaceColor::DisplayP3;
    let output_linear = format.is_srgb() || matches!(color, crate::SdrSurfaceColor::ExtendedLinearSrgb | crate::SdrSurfaceColor::WindowsScrgb);
    let output_pq = color == crate::SdrSurfaceColor::Bt2100Pq;
    let white_scale = if color == crate::SdrSurfaceColor::WindowsScrgb { 2.5375 } else { 1. };
    format!(
        "const OUTPUT_8BIT:bool={output_8bit};\nconst OUTPUT_SRGB:bool={};\nconst OUTPUT_P3:bool={output_p3};\n\
         const OUTPUT_LINEAR:bool={output_linear};\nconst OUTPUT_PQ:bool={output_pq};\nconst OUTPUT_WHITE_SCALE:f32={white_scale:.4};\n\
         {}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n{}",
        format.is_srgb(),
        crate::view_color::transform("view_ui_rgb", layer_core::color::RgbSpace::Srgb, color.primaries()),
        crate::view_color::transform("view_ui_srgb", color.primaries(), layer_core::color::RgbSpace::Srgb),
        crate::view_color::matrix_shader("view_srgb_bt2020", layer_core::color::hdr::srgb_to_bt2020()),
        crate::view_color::matrix_shader("view_bt2020_srgb", layer_core::color::hdr::bt2020_to_srgb()),
        include_str!("sdr_color.wgsl"),
        include_str!("pq.wgsl"),
        include_str!("dither.wgsl"),
        include_str!("../../../assets/shaders/glass-contrast.wgsl"),
        layer_render::CAPY_CORNER_CURVE.wgsl_helpers(),
        include_str!("backdrop_blur.wgsl"),
    )
}

impl Recipes {
    pub fn new(device: &crate::PipelineDevice, format: wgpu::TextureFormat, color: crate::SdrSurfaceColor) -> Self {
        let output_8bit = matches!(
            format,
            wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Rgba8UnormSrgb
                | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let raw_srgb_views = format.is_srgb() && color == crate::SdrSurfaceColor::Srgb;
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("backdrop blur"),
            source: wgpu::ShaderSource::Wgsl(shader_source(format, color).into()),
        });
        let layout = crate::bindings::layout(device, "backdrop blur", &[
            crate::bindings::texture(0, wgpu::ShaderStages::VERTEX_FRAGMENT, true),
            crate::bindings::sampler(
                1,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::SamplerBindingType::Filtering,
            ),
            crate::bindings::buffer(
                2,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BufferBindingType::Uniform,
                true,
                wgpu::BufferSize::new(PASS_SIZE),
            ),
        ]);
        let chrome_layout = crate::bindings::layout(device, "backdrop chrome", &[
            crate::bindings::texture(0, wgpu::ShaderStages::FRAGMENT, true),
        ]);
        let body_layout = crate::bindings::layout(device, "backdrop contrast body", &[
            crate::bindings::texture_array(1, wgpu::ShaderStages::FRAGMENT, true),
        ]);
        let rail_layout = crate::bindings::layout(device, "backdrop rail glass", &[
            crate::bindings::texture(0, wgpu::ShaderStages::FRAGMENT, true),
            crate::bindings::sampler(1, wgpu::ShaderStages::FRAGMENT, wgpu::SamplerBindingType::Filtering),
            crate::bindings::texture(3, wgpu::ShaderStages::FRAGMENT, true),
            crate::bindings::buffer(
                4,
                wgpu::ShaderStages::VERTEX_FRAGMENT,
                wgpu::BufferBindingType::Uniform,
                true,
                wgpu::BufferSize::new(RAIL_UNIFORM_SIZE),
            ),
        ]);
        let rail_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop rail glass"),
            bind_group_layouts: &[Some(&rail_layout)],
            immediate_size: 0,
        });
        let contrast_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop contrast regions"),
            bind_group_layouts: &[Some(&layout), Some(&body_layout)],
            immediate_size: 0,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop blur"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let chrome_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop glass chrome interiors"),
            bind_group_layouts: &[Some(&layout), Some(&chrome_layout)],
            immediate_size: 0,
        });
        let pipeline_in = |layout, label, vertex, fragment, buffers: &[Option<wgpu::VertexBufferLayout<'_>>], blend| {
            crate::present::surface_pipeline(device, label, layout, &shader, [vertex, fragment],
                buffers.first().cloned().flatten(), format, blend)
        };
        let pipeline = |label, vertex, fragment, buffers: &[Option<wgpu::VertexBufferLayout<'_>>], blend| {
            pipeline_in(&pipeline_layout, label, vertex, fragment, buffers, blend)
        };
        let down = pipeline("backdrop blur down", "fullscreen", "down", &[], None);
        let up = pipeline("backdrop blur up", "fullscreen", "up", &[], None);
        let by_strength = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Constant,
            dst_factor: wgpu::BlendFactor::OneMinusConstant,
            operation: wgpu::BlendOperation::Add,
        };
        let by_strength = Some(wgpu::BlendState { color: by_strength, alpha: by_strength });
        let fill = pipeline("backdrop glass interiors", "fullscreen", "fill", &[], None);
        let fill_faded = pipeline("backdrop faded glass interiors", "fullscreen", "fill", &[], by_strength);
        let fill_quarter = pipeline("backdrop glass interiors quarter", "fullscreen", "fill_quarter", &[], by_strength);
        let fill_chrome = output_8bit.then(|| {
            crate::present::surface_pipeline(
                device,
                "backdrop glass chrome interiors",
                &chrome_pipeline_layout,
                &shader,
                ["fullscreen", "fill_chrome"],
                None,
                format,
                None,
            )
        });
        let chrome_quarter = crate::present::surface_pipeline(
            device,
            "backdrop chrome quarter",
            &chrome_pipeline_layout,
            &shader,
            ["fullscreen", "chrome_quarter"],
            None,
            format,
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let keep_alpha = wgpu::BlendState {
            color: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING.color,
            alpha: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::Zero,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
        };
        let edges = [Some(wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Edge>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &EDGE_ATTRS,
        })];
        let region = pipeline("backdrop blur regions", "region_vertex", "region_fragment", &edges, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        let region_quarter = pipeline("backdrop blur regions quarter", "region_vertex", "region_fragment_quarter", &edges, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        let region_contrast = pipeline_in(&contrast_pipeline_layout, "backdrop contrast regions", "region_contrast_vertex", "region_contrast_fragment",
            &edges, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        let region_contrast_quarter = pipeline_in(&contrast_pipeline_layout, "backdrop contrast regions quarter", "region_contrast_vertex", "region_contrast_fragment_quarter",
            &edges, Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
        let attachments = 1 + BODY_LAYERS as u32;
        let up_bodies = format.target_pixel_byte_cost()
            .is_some_and(|cost| cost * attachments <= device.limits().max_color_attachment_bytes_per_sample && attachments <= device.limits().max_color_attachments)
            .then(|| {
                let (device, layout, shader) = (device.for_recipe(), pipeline_layout.clone(), crate::Deferred::<wgpu::ShaderModule>::from(&shader));
                crate::Deferred::pipeline(move |mode| {
                    let target = Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL });
                    mode.render(&device, &wgpu::RenderPipelineDescriptor {
                        label: Some("backdrop blur up and contrast bodies"),
                        layout: Some(&layout),
                        vertex: wgpu::VertexState { module: &shader, entry_point: Some("fullscreen"), compilation_options: Default::default(), buffers: &[] },
                        fragment: Some(wgpu::FragmentState {
                            module: &shader,
                            entry_point: Some("up_bodies"),
                            compilation_options: Default::default(),
                            targets: &[target.clone(), target.clone(), target.clone(), target],
                        }),
                        primitive: Default::default(),
                        depth_stencil: None,
                        multisample: Default::default(),
                        multiview_mask: None,
                        cache: None,
                    })
                })
            });
        let fallback_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("backdrop glass fallbacks"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let fallback = crate::present::surface_pipeline(device, "backdrop glass fallbacks", &fallback_layout, &shader,
            ["fallback_vertex", "fallback_fragment"],
            Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Fallback>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &FALLBACK_ATTRS,
            }),
            format, Some(keep_alpha));
        let rail_shadow = pipeline_in(
            &rail_pipeline_layout,
            "backdrop rail shadow",
            "rail_glass_vertex",
            "rail_shadow_fragment",
            &[],
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        let rail_glass = pipeline_in(
            &rail_pipeline_layout,
            "backdrop rail glass",
            "rail_glass_vertex",
            "rail_glass_fragment",
            &[],
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );
        Self { layout, chrome_layout, body_layout, rail_layout, raw_srgb_views, down, up, fill, fill_faded, fill_quarter, fill_chrome, chrome_quarter, region, region_quarter, region_contrast, region_contrast_quarter, up_bodies, fallback, rail_shadow, rail_glass, sampler: device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("backdrop blur"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default()
        }) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawStep {
    NonRailRange(usize, usize),
    RailGroup(usize),
}

pub(crate) fn build_draw_schedule(total_regions: usize, rail_group_orders: &[usize]) -> Vec<DrawStep> {
    let mut steps = Vec::new();
    let mut cursor = 0usize;
    for (group_idx, &order) in rail_group_orders.iter().enumerate() {
        let stop = order.min(total_regions);
        if cursor < stop {
            steps.push(DrawStep::NonRailRange(cursor, stop));
        }
        steps.push(DrawStep::RailGroup(group_idx));
        cursor = cursor.max(stop);
    }
    if cursor < total_regions {
        steps.push(DrawStep::NonRailRange(cursor, total_regions));
    }
    steps
}

impl BackdropBlur {
    pub(crate) fn fallback(&self) -> &crate::Deferred<wgpu::RenderPipeline> {
        &self.fallback
    }

    pub(crate) fn draw_fallbacks(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass, fallbacks: &[(BackdropRegion, [f32; 4])], turns: u32, target: [u32; 2]) {
        if fallbacks.is_empty() || !self.fallback.ready() {
            return;
        }
        let logical = if turns % 2 == 1 { [target[1] as f32, target[0] as f32] } else { target.map(|v| v as f32) };
        let inv_w = 1. / target[0].max(1) as f32;
        let inv_h = 1. / target[1].max(1) as f32;
        let instances: Vec<Fallback> = fallbacks.iter()
            .map(|(region, color)| Fallback {
                region: region.rotated(turns, logical),
                color: *color,
                target: [inv_w, inv_h, 0., 0.],
            })
            .collect();
        let bytes = unsafe { std::slice::from_raw_parts(instances.as_ptr().cast::<u8>(), std::mem::size_of_val(instances.as_slice())) };
        let buffer = wgpu::util::DeviceExt::create_buffer_init(device, &wgpu::util::BufferInitDescriptor {
            label: Some("backdrop glass fallbacks"), contents: bytes, usage: wgpu::BufferUsages::VERTEX,
        });
        pass.set_pipeline(&self.fallback);
        pass.set_vertex_buffer(0, buffer.slice(..));
        pass.draw(0..6, 0..instances.len() as u32);
    }
}

impl BackdropBlur {
    pub fn pipelines(&self) -> impl Iterator<Item = &crate::Deferred<wgpu::RenderPipeline>> {
        [&self.down, &self.up, &self.fill, &self.fill_faded, &self.region, &self.region_contrast, &self.fallback, &self.rail_shadow, &self.rail_glass]
            .into_iter().chain(self.fill_chrome.as_ref()).chain(self.up_bodies.as_ref())
    }
    pub fn quarter_pipelines(&self) -> [&crate::Deferred<wgpu::RenderPipeline>; 4] {
        [&self.fill_quarter, &self.region_quarter, &self.region_contrast_quarter, &self.chrome_quarter]
    }
    pub fn from_recipes(device: &crate::PipelineDevice, format: wgpu::TextureFormat, recipes: &Recipes) -> Self {
        let Recipes { layout, chrome_layout, body_layout, rail_layout, raw_srgb_views, sampler, down, up, fill, fill_faded, fill_quarter, fill_chrome, chrome_quarter, region, region_quarter, region_contrast, region_contrast_quarter, up_bodies, fallback, rail_shadow, rail_glass } = recipes;
        let rail_uniform_capacity = 2usize;
        Self {
            style: BackdropBlurStyle::default(),
            format,
            raw_srgb_views: *raw_srgb_views,
            layout: layout.clone(),
            chrome_layout: chrome_layout.clone(),
            body_layout: body_layout.clone(),
            rail_layout: rail_layout.clone(),
            sampler: sampler.clone(),
            down: down.clone(),
            up: up.clone(),
            fill: fill.clone(),
            fill_faded: fill_faded.clone(),
            fill_quarter: fill_quarter.clone(),
            fill_chrome: fill_chrome.clone(),
            chrome_quarter: chrome_quarter.clone(),
            region: region.clone(),
            region_quarter: region_quarter.clone(),
            region_contrast: region_contrast.clone(),
            region_contrast_quarter: region_contrast_quarter.clone(),
            up_bodies: up_bodies.clone(),
            fallback: fallback.clone(),
            rail_shadow: rail_shadow.clone(),
            rail_glass: rail_glass.clone(),
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("backdrop blur passes"),
                size: PASS_STRIDE * PASS_SLOTS,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            rail_uniform: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("backdrop rail glass uniform"),
                size: RAIL_UNIFORM_STRIDE * rail_uniform_capacity as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            rail_uniform_capacity,
            rail_uniform_cache: RailUniformCache::new(),
            passes: Vec::new(),
            cache: None,
            rail_cache: None,
            rail_group: None,
            rail_groups: Vec::new(),
            body: None,
            body_rules: [None; BODY_LAYERS],
            chrome_group: None,
            levels: Vec::new(),
            extent: [0; 2],
            logical: [0; 2],
            turns: 0,
            regions: Vec::new(),
            placed: Vec::new(),
            drawn: Vec::new(),
            interiors: Vec::new(),
            solid: Vec::new(),
            hold: false,
            planner: BlurPlanner::new(),
            rail_blur: RailBlurState::default(),
            paper_axes: [[0.0; 4]; 2],
            held_paper: [[0.0; 4]; 9],
            pending_held_paper: None,
            edge_areas: Vec::new(),
            region_buffer: None,
            uploaded: Arc::new(AtomicBool::new(false)),
            frames: [0; 2],
        }
    }

    pub fn style(&self) -> BackdropBlurStyle {
        self.style
    }

    pub(crate) fn margin(&self) -> u32 {
        self.style.margin()
    }

    pub fn regions(&self) -> &[BackdropRegion] {
        &self.regions
    }

    pub fn set_style(&mut self, style: BackdropBlurStyle) {
        let style = BackdropBlurStyle { levels: style.levels.clamp(3, 6), ..style };
        if self.style != style {
            self.style = style;
            self.levels.clear();
            self.planner.valid.clear();
            self.rail_blur.clear();
            self.uploaded.store(false, Ordering::Release);
        }
    }

    pub fn set_regions(&mut self, regions: &[BackdropRegion]) {
        if self.regions != regions {
            self.regions.clear();
            self.regions.extend_from_slice(regions);
        }
    }

    pub fn set_hold(&mut self, hold: bool) {
        self.hold = hold;
    }

    pub fn invalidate(&mut self) -> Vec<PixelRect> {
        let drained: Vec<PixelRect> = self.drawn.drain(..).map(|(_, b)| b).collect();
        self.interiors.clear();
        self.solid.clear();
        self.planner.clear_all();
        self.rail_blur.clear();
        self.rail_uniform_cache.clear();
        drained
    }

    pub fn texture_bytes(&self) -> u64 {
        let cache = self.cache.as_ref().map_or(0, |(tex, _)| crate::texture_bytes(tex));
        let rail_cache = self.rail_cache.as_ref().map_or(0, |(tex, _)| crate::texture_bytes(tex));
        let body = self.body.as_ref().and_then(|(layers, _)| layers.first())
            .map_or(0, |(view, _)| crate::texture_bytes(view.texture()));
        let levels: u64 = self.levels.iter().map(|(tex, _)| crate::texture_bytes(tex)).sum();
        cache + rail_cache + body + levels
    }

    pub fn needs_refresh(&self) -> bool {
        !self.hold && !self.planner.held.is_empty()
    }

    pub fn settling(&self) -> bool {
        !self.hold && self.planner.moving
    }

    pub fn solid(&self) -> &[PixelRect] {
        &self.solid
    }

    pub fn frames(&self) -> [u64; 2] {
        self.frames
    }

    fn bind(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        crate::bindings::group(device, "backdrop blur", &self.layout, [
            wgpu::BindingResource::TextureView(view),
            wgpu::BindingResource::Sampler(&self.sampler),
            wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &self.uniforms, offset: 0, size: wgpu::BufferSize::new(PASS_SIZE), }),
        ])
    }

    fn placed_bounds(&self) -> Vec<(BackdropRegion, PixelRect)> {
        self.placed
            .iter()
            .map(|r| (*r, r.clipped(rect_to_pixels(r.bounds, self.extent, 0.), self.extent)))
            .filter(|(_, b)| !b.is_empty())
            .collect()
    }

    fn interior(&self, work: PixelRect) -> PixelRect {
        let reach = self.style.reach();
        let [width, height] = self.extent;
        PixelRect::new(
            if work.min_x() == 0 { 0 } else { work.min_x() + reach },
            if work.min_y() == 0 { 0 } else { work.min_y() + reach },
            if work.max_x() == width { width } else { work.max_x().saturating_sub(reach) },
            if work.max_y() == height { height } else { work.max_y().saturating_sub(reach) },
        )
    }

    fn level_size(&self, shift: u32) -> [u32; 2] {
        self.extent.map(|v| v.div_ceil(1 << shift).max(1))
    }

    fn padded_level_size(&self, shift: u32) -> [u32; 2] {
        let pad = 2 * self.style.margin();
        self.extent.map(|v| (v + pad).div_ceil(1 << shift).max(1))
    }

    fn prepare(&mut self, device: &wgpu::Device, uploads: &mut crate::Uploads, encoder: &mut wgpu::CommandEncoder, extent: [u32; 2]) -> Result<(), crate::GpuRasterError> {
        let levels = self.style.levels;
        if self.extent != extent || self.levels.len() + 1 != levels as usize {
            self.extent = extent;
            let format = self.format;
            let texture = |size: [u32; 2]| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("backdrop blur level"),
                    size: wgpu::Extent3d {
                        width: size[0],
                        height: size[1],
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
            };
            let quarter = self.level_size(2);
            let cache = texture(quarter);
            let group = self.bind(device, &cache.create_view(&Default::default()));
            self.cache = Some((cache, group));
            self.rail_cache = None;
            self.rail_group = None;
            self.rail_blur.clear();
            let body = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("backdrop contrast bodies"),
                size: wgpu::Extent3d { width: quarter[0], height: quarter[1], depth_or_array_layers: BODY_LAYERS as u32 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let layers = (0..BODY_LAYERS as u32).map(|layer| {
                let view = body.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: layer, array_layer_count: Some(1), ..Default::default()
                });
                let group = self.bind(device, &view);
                (view, group)
            }).collect();
            let all = body.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
            let group = crate::bindings::group(device, "backdrop contrast bodies", &self.body_layout, [
                wgpu::BindingResource::TextureView(&all),
            ]);
            self.body = Some((layers, group));
            self.levels = (2..=levels)
                .map(|shift| {
                    let texture = texture(self.padded_level_size(shift));
                    let group = self.bind(device, &texture.create_view(&Default::default()));
                    (texture, group)
                })
                .collect();
            self.planner.valid.clear();
            self.uploaded.store(false, Ordering::Release);
        }
        if self.uploaded.load(Ordering::Acquire) {
            return Ok(());
        }
        self.passes.resize(PASS_STRIDE as usize * (QUARTER_PASS_BASE as usize + 9), 0);
        self.passes.fill(0);
        let quarter = self.level_size(2);
        let (offset, turns, reprojection, paper_axes, held_paper, body_rules) = (self.style.offset, self.turns as f32, self.planner.reprojection.0, self.paper_axes, self.held_paper, self.body_rules);
        let ext_f = [extent[0] as f32, extent[1] as f32];
        let write = |passes: &mut [u8], index: u32, target: [u32; 2], source: [u32; 2], uv_origin: [f32; 2], sample_map: [f32; 4], mirror: [f32; 4]| {
            let slot = &mut passes[index as usize * PASS_STRIDE as usize..];
            let values = [
                1. / target[0] as f32,
                1. / target[1] as f32,
                0.5 / source[0] as f32,
                0.5 / source[1] as f32,
                offset,
                turns,
                0.25 / quarter[0] as f32,
                0.25 / quarter[1] as f32,
            ]
            .into_iter()
            .chain(reprojection)
            .chain(uv_origin)
            .chain(body_rules.iter().flat_map(|rule| rule.unwrap_or([[0.; 4]; 2])).flatten())
            .chain(paper_axes.into_iter().flatten())
            .chain(sample_map)
            .chain(mirror)
            .chain(held_paper.into_iter().flatten());
            for (dst, v) in slot.as_chunks_mut::<4>().0.iter_mut().zip(values) {
                *dst = v.to_ne_bytes();
            }
        };
        let full_map = [1., 0., ext_f[0], ext_f[1]];
        let identity_mirror = [1., 1., 0., 0.];
        write(&mut self.passes, 0, extent, quarter, [0.; 2], full_map, identity_mirror);
        for shift in 3..=levels {
            let (target, source) = (self.padded_level_size(shift), self.padded_level_size(shift - 1));
            write(&mut self.passes, shift - 2, target, source, [0.; 2], full_map, identity_mirror);
        }
        let margin_q = (self.style.margin() >> 2) as f32;
        for shift in 2..levels {
            let uv_origin = if shift == 2 { [margin_q; 2] } else { [0.; 2] };
            let (target, source) = (self.padded_level_size(shift), self.padded_level_size(shift + 1));
            write(&mut self.passes, levels + shift - 3, target, source, uv_origin, full_map, identity_mirror);
        }
        let padded_full = self.padded_level_size(2).map(|v| v * 4);
        let q_map = [4., self.style.margin() as f32, ext_f[0], ext_f[1]];
        for qx in 0..3u32 {
            let (sx, ox) = match qx { 0 => (-1., 0.), 1 => (1., 0.), _ => (-1., 2. * ext_f[0]) };
            for qy in 0..3u32 {
                let (sy, oy) = match qy { 0 => (-1., 0.), 1 => (1., 0.), _ => (-1., 2. * ext_f[1]) };
                write(&mut self.passes, QUARTER_PASS_BASE + qx * 3 + qy, padded_full, quarter, [0.; 2], q_map, [sx, sy, ox, oy]);
            }
        }
        let write = crate::submission::CacheWrite::shared(self.uploaded.clone());
        uploads.write(encoder, &self.uniforms, &self.passes)?;
        self.interiors.clear();
        self.solid.clear();
        let mut edges = Vec::with_capacity(8 * self.placed.len());
        let mut edge_orders = Vec::with_capacity(8 * self.placed.len());
        let outlines: Vec<PixelRect> = self.placed.iter().map(|region| {
            if region.shape[1] == 0. || region.is_rail() { return PixelRect::EMPTY; }
            let r = rect_to_pixels(region.bounds, extent, 1.);
            if region.has_clip() { r.intersect(rect_to_pixels(region.clip_rect, extent, 1.)) } else { r }
        }).collect();
        let (mut cross, mut rest, mut next_rest, mut free, mut kept) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for (index, region) in self.placed.iter().enumerate() {
            if region.shape[1] == 0. || region.is_rail() { continue; }
            let [x, y, w, h] = region.bounds;
            let round = region.radii.iter().fold(0f32, |a, b| a.max(*b)).ceil() + 1.;
            let lines = |start: f32, size: f32, max: u32| {
                let clamp = |v: f32| v.clamp(0., max as f32) as u32;
                [start - 1., (start + 2.).ceil(), (start + round).ceil(), (start + size - round).floor(),
                    (start + size - 2.).floor(), (start + size + 1.).ceil()].map(clamp)
            };
            let [xs, ys] = [lines(x, w, extent[0]), lines(y, h, extent[1])];
            let edge = |area: PixelRect| Edge { region: *region, area: [area.min_x(), area.min_y(), area.width(), area.height()].map(|v| v as f32) };
            let mut whole = PixelRect::new(xs[0], ys[0], xs[5], ys[5]);
            let clip_safe = region.has_clip().then(|| {
                whole = whole.intersect(rect_to_pixels(region.clip_rect, extent, 1.));
                if region.clip_shape[0] == BackdropRegion::CLIP_SUPERELLIPSE || region.clip_radii.iter().any(|r| *r < 0.) {
                    return PixelRect::EMPTY;
                }
                let [cx, cy, cw, ch] = region.clip_rect;
                let inset = region.clip_radii.iter().fold(0f32, |a, b| a.max(*b)).ceil() + 2.;
                let clamp = |v: f32, max: u32| v.clamp(0., max as f32) as u32;
                PixelRect::new(clamp((cx + inset).ceil(), extent[0]), clamp((cy + inset).ceil(), extent[1]),
                    clamp((cx + cw - inset).floor(), extent[0]), clamp((cy + ch - inset).floor(), extent[1]))
            });
            if whole.is_empty() { continue; }
            let body = (region.contrast_options[1] >= 4.).then(|| (region.contrast_options[1] - 4.) as usize);
            let rounded = region.shape[0] > 0. && region.radii.iter().all(|r| *r >= 0.);
            let column = PixelRect::new(xs[2], ys[1], xs[3], ys[4]);
            cross.clear();
            if rounded {
                cross.extend(std::iter::once(column).chain(PixelRect::new(xs[1], ys[2], xs[4], ys[3]).subtract(column))
                    .map(|piece| clip_safe.map_or(piece, |safe| piece.intersect(safe)))
                    .filter(|piece| !piece.is_empty()));
            }
            if region.shape[1] >= 1. { self.solid.extend(&cross); }
            if cross.is_empty() || (region.has_contrast() && body.is_none()) {
                edges.push(edge(whole));
                edge_orders.push(index);
                continue;
            }
            rest.clear();
            rest.push(whole);
            for &piece in &cross {
                next_rest.clear();
                next_rest.extend(rest.drain(..).flat_map(|r| r.subtract(piece)).filter(|r| !r.is_empty()));
                std::mem::swap(&mut rest, &mut next_rest);
                free.clear();
                free.push(piece);
                for (other, &cutter) in outlines.iter().enumerate() {
                    if other == index || piece.intersect(cutter).is_empty() { continue; }
                    kept.clear();
                    for fragment in free.drain(..) {
                        rest.extend(Some(fragment.intersect(cutter)).filter(|hit| !hit.is_empty()));
                        kept.extend(fragment.subtract(cutter).into_iter().filter(|f| !f.is_empty()));
                    }
                    std::mem::swap(&mut free, &mut kept);
                }
                self.interiors.extend(free.drain(..).map(|f| (f, InteriorFill { body, strength: region.shape[1], order: index })));
            }
            for r in rest.drain(..) {
                edges.push(edge(r));
                edge_orders.push(index);
            }
        }
        self.edge_areas = edges.iter().zip(edge_orders).map(|(edge, order)| {
            let [x, y, w, h] = edge.area;
            (PixelRect::new(x.floor() as u32, y.floor() as u32, (x + w).ceil() as u32, (y + h).ceil() as u32), edge.region.has_contrast(), order)
        }).collect();
        if !edges.is_empty() {
            let bytes = unsafe {
                std::slice::from_raw_parts(edges.as_ptr().cast::<u8>(), std::mem::size_of_val(edges.as_slice()))
            };
            if self.region_buffer.as_ref().is_none_or(|b| b.size() < bytes.len() as u64) {
                self.region_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("backdrop regions"),
                    size: (bytes.len() as u64).next_power_of_two(),
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            uploads.write(encoder, self.region_buffer.as_ref().unwrap(), bytes)?;
        }
        self.uploaded.store(true, Ordering::Release);
        write.track_raw(&uploads.device,encoder);
        Ok(())
    }

    fn interior_group(&self, body: Option<usize>) -> Option<&wgpu::BindGroup> {
        match (body, &self.body) {
            (Some(slot), Some((layers, _))) => Some(&layers[slot].1),
            (Some(_), None) => None,
            (None, _) => self.cache.as_ref().map(|(_, group)| group),
        }
    }

    fn fill_interiors(&self, pass: &mut wgpu::RenderPass, mut areas: Vec<(PixelRect, InteriorFill)>, dyn_offset: u32) {
        areas.sort_by(|(_, a), (_, b)| a.body.cmp(&b.body).then(a.strength.total_cmp(&b.strength)));
        let mut bound: Option<(Option<usize>, f32)> = None;
        for (area, fill) in areas {
            let key = (fill.body, fill.strength);
            if bound != Some(key) {
                let Some(group) = self.interior_group(fill.body) else { continue };
                pass.set_bind_group(0, group, &[dyn_offset]);
                let strength = f64::from(fill.strength);
                pass.set_blend_constant(wgpu::Color { r: strength, g: strength, b: strength, a: strength });
                bound = Some(key);
            }
            pass.set_scissor_rect(area.min_x(), area.min_y(), area.width(), area.height());
            pass.draw(0..3, 0..1);
        }
    }

    pub fn interiors_in(&self, repaint: PixelRect) -> Vec<(PixelRect, InteriorFill)> {
        self.interiors.iter()
            .filter_map(|&(r, fill)| {
                let hit = r.intersect(repaint);
                (!hit.is_empty()).then_some((hit, fill))
            })
            .collect()
    }

    pub(crate) fn set_held_paper(&mut self, held_paper: Option<HeldPaper>) {
        self.pending_held_paper = held_paper;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn encode(
        &mut self,
        renderer: &crate::WgpuRasterizer,
        encoder: &mut wgpu::CommandEncoder,
        uploads: &mut crate::Uploads,
        logical: [u32; 2],
        turns: u32,
        camera: Affine,
        document_extent: [u32; 2],
        moved: bool,
        damage: Option<&[PixelRect]>,
        viewport: impl Fn(&BackdropBlur, &mut wgpu::RenderPass, PixelRect),
        timestamps: Option<wgpu::RenderPassTimestampWrites>,
        repaint: &mut Vec<PixelRect>,
    ) -> Result<bool, crate::GpuRasterError> {
        let turns = turns % 4;
        if self.turns != turns {
            self.turns = turns;
            self.uploaded.store(false, Ordering::Release);
        }
        let extent = if turns.is_multiple_of(2) { logical } else { [logical[1], logical[0]] };
        let size = logical.map(|v| v as f32);
        let mut placed: Vec<BackdropRegion> = self.regions.iter().map(|r| r.rotated(turns, size)).collect();
        let allow_admit = self.up_bodies.is_some() && !self.hold && !moved;
        let admitted = assign_body_slots(&mut self.body_rules, &mut placed, allow_admit).contains(&true);
        if admitted {
            self.planner.valid.clear();
        }
        if placed != self.placed {
            self.placed = placed;
            self.uploaded.store(false, Ordering::Release);
        }
        if self.placed.is_empty() || extent[0] == 0 || extent[1] == 0 {
            repaint.extend(self.drawn.drain(..).map(|(_, b)| b));
            self.interiors.clear();
            self.solid.clear();
            self.levels.clear();
            self.cache = None;
            self.rail_cache = None;
            self.rail_group = None;
            self.rail_groups.clear();
            self.rail_uniform_cache.clear();
            self.body = None;
            self.planner.clear_all();
            self.rail_blur.clear();
            self.paper_axes = [[0.0; 4]; 2];
            self.held_paper = [[0.0; 4]; 9];
            self.extent = [0; 2];
            self.logical = [0; 2];
            return Ok(false);
        }
        self.logical = logical;
        self.rail_groups = compute_rail_groups(&self.regions, logical, turns);
        self.prepare(renderer.device(), uploads, encoder, extent)?;
        let drawn = self.placed_bounds();
        if self.drawn != drawn {
            repaint_changed_regions(&self.drawn, &drawn, repaint);
            self.drawn = drawn;
        }
        let mut rail_blur_bounds = Vec::new();
        let mut non_rail_bounds = Vec::new();
        for (r, b) in &self.drawn {
            if r.is_rail() {
                let adapt_pad = (8.0 * r.shape[3]).ceil() as u32 + 2;
                rail_blur_bounds.push(b.expand(adapt_pad, extent));
            } else if r.probes() {
                non_rail_bounds.push(b.union(rect_to_pixels(r.probe_rect(), extent, 1.)));
            } else if r.mesh_id != 0 {
                non_rail_bounds.push(*b);
            } else {
                non_rail_bounds.push(b.union(r.clipped(rect_to_pixels(r.probe_rect(), extent, 0.), extent)));
            }
        }
        let reach = self.style.reach();
        let document = camera.then(surface_rotation(turns, size));
        let paper_axes = paper_coverage_axes(document, document_extent, self.style.blur_half_width());
        let mut held_paper = [[0.0; 4]; 9];
        if let Some(held) = self.pending_held_paper {
            for (i, layer) in held.layers[..held.count.min(MAX_HELD_PAPERS)].iter().enumerate() {
                if layer.weight <= 0.0 {
                    continue;
                }
                let held_doc = Affine(layer.document_to_surface).then(surface_rotation(turns, size));
                let [hx, hy] = paper_coverage_axes(held_doc, layer.document_extent, self.style.blur_half_width());
                held_paper[i] = hx;
                held_paper[MAX_HELD_PAPERS + i] = hy;
                held_paper[2 * MAX_HELD_PAPERS][i] = layer.weight.clamp(0.0, 1.0);
            }
        }
        let axes_changed = self.paper_axes != paper_axes || self.held_paper != held_paper;
        let cached_surround = self.body_rules.iter().any(|slot| slot.is_some_and(|[_, o]| is_surround_step(o)));
        let had_main_reproj = self.planner.reprojection != Affine::IDENTITY;
        let main_plan = if non_rail_bounds.is_empty() {
            self.planner.clear_all();
            None
        } else {
            Some(self.planner.plan(
                extent,
                reach,
                document,
                moved,
                admitted,
                self.hold,
                axes_changed,
                cached_surround,
                damage,
                &non_rail_bounds,
            ))
        };
        let rail_work = plan_rail_blur(
            &mut self.rail_blur,
            self.rail_cache.is_some(),
            extent,
            reach,
            document,
            damage,
            &rail_blur_bounds,
        );
        let mut wrote_timestamps = false;
        let mut total_work_px = 0u64;
        let mut report_work = false;
        if let Some(plan) = main_plan {
            if plan.reprojected {
                if plan.reproj_changed {
                    self.patch_pass_field(REPROJECTION_OFFSET as usize, &plan.reprojection.0);
                    self.upload_passes(uploads, encoder)?;
                }
                self.frames[1] += 1;
            } else {
                if axes_changed {
                    self.paper_axes = paper_axes;
                    self.held_paper = held_paper;
                    self.patch_pass_field(PAPER_AXES_OFFSET as usize, paper_axes.as_flattened());
                    self.patch_pass_field(HELD_PAPER_OFFSET as usize, held_paper.as_flattened());
                }
                if plan.reproj_changed {
                    self.patch_pass_field(REPROJECTION_OFFSET as usize, &plan.reprojection.0);
                }
                if axes_changed || plan.reproj_changed {
                    self.upload_passes(uploads, encoder)?;
                }
                report_work = true;
                total_work_px += plan.work.iter().map(|r| r.area()).sum::<u64>();
                if plan.work.is_empty() {
                    if axes_changed {
                        for (_, bounds) in self.drawn.iter().filter(|(r, _)| r.surround_step()) {
                            if !repaint.contains(bounds) {
                                repaint.push(*bounds);
                            }
                        }
                    }
                    self.frames[1] += 1;
                } else {
                    self.frames[0] += 1;
                    let cache = &self.cache.as_ref().unwrap().0;
                    self.compute(encoder, &plan.work, cache, true, &viewport, timestamps.clone());
                    wrote_timestamps = timestamps.is_some();
                    for b in plan.fresh {
                        if !repaint.contains(&b) {
                            repaint.push(b);
                        }
                    }
                    repaint_changed_glass(&self.drawn, extent, &plan.cached, &plan.changed, repaint);
                }
            }
        } else if had_main_reproj {
            self.patch_pass_field(REPROJECTION_OFFSET as usize, &Affine::IDENTITY.0);
            self.upload_passes(uploads, encoder)?;
        }
        if !rail_blur_bounds.is_empty() {
            self.ensure_rail_cache(renderer.device());
            if !rail_work.is_empty() {
                report_work = true;
                total_work_px += rail_work.iter().map(|r| r.area()).sum::<u64>();
                let rail_ts = if wrote_timestamps { None } else { timestamps.clone() };
                let rail_cache = &self.rail_cache.as_ref().unwrap().0;
                self.compute(encoder, &rail_work, rail_cache, false, &viewport, rail_ts.clone());
                wrote_timestamps |= rail_ts.is_some();
                for (_, drawn_bounds) in self.drawn.iter().filter(|(r, _)| r.is_rail()) {
                    if !repaint.contains(drawn_bounds) {
                        repaint.push(*drawn_bounds);
                    }
                }
            }
        } else {
            self.rail_cache = None;
            self.rail_group = None;
            self.rail_uniform_cache.clear();
        }
        if report_work {
            crate::performance_trace::counter(c"Capy backdrop work pixels", total_work_px);
        }
        Ok(wrote_timestamps)
    }

    fn ensure_rail_cache(&mut self, device: &wgpu::Device) {
        if self.rail_cache.is_some() {
            return;
        }
        let quarter = self.level_size(2);
        let format = self.format;
        let alt = format.remove_srgb_suffix();
        let views: &[wgpu::TextureFormat] = if self.raw_srgb_views { &[alt] } else { &[] };
        let tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("backdrop rail blur cache"),
            size: wgpu::Extent3d {
                width: quarter[0],
                height: quarter[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: views,
        });
        let view = if self.raw_srgb_views {
            tex.create_view(&wgpu::TextureViewDescriptor { format: Some(alt), ..Default::default() })
        } else {
            tex.create_view(&Default::default())
        };
        self.rail_cache = Some((tex, view));
        self.rail_group = None;
    }

    fn patch_pass_field(&mut self, offset: usize, values: &[f32]) {
        for slot in [0usize, self.style.levels as usize - 1].into_iter().chain(QUARTER_PASS_BASE as usize..QUARTER_PASS_BASE as usize + 9) {
            let dst = &mut self.passes[slot * PASS_STRIDE as usize + offset..];
            for (chunk, v) in dst.as_chunks_mut::<4>().0.iter_mut().zip(values) {
                *chunk = v.to_ne_bytes();
            }
        }
    }

    fn upload_passes(&self, uploads: &mut crate::Uploads, encoder: &mut wgpu::CommandEncoder) -> Result<(), crate::GpuRasterError> {
        let write = crate::submission::CacheWrite::shared(self.uploaded.clone());
        uploads.write(encoder, &self.uniforms, &self.passes)?;
        write.track_raw(&uploads.device, encoder);
        Ok(())
    }

    fn compute(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        work: &[PixelRect],
        target: &wgpu::Texture,
        write_bodies: bool,
        viewport: &impl Fn(&BackdropBlur, &mut wgpu::RenderPass, PixelRect),
        timestamps: Option<wgpu::RenderPassTimestampWrites>,
    ) {
        let levels = self.style.levels;
        let pass = |encoder: &mut wgpu::CommandEncoder,
                    texture: &wgpu::Texture,
                    bodies: &[&wgpu::TextureView],
                    rects: &[PixelRect],
                    shift: u32,
                    load: wgpu::LoadOp<wgpu::Color>,
                    timestamps: Option<wgpu::RenderPassTimestampWrites>,
                    draw: &dyn Fn(&mut wgpu::RenderPass, PixelRect)| {
            let size = texture.size();
            let view = texture.create_view(&Default::default());
            let attachments: Vec<_> = std::iter::once(&view).chain(bodies.iter().copied()).map(|view| Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })).collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("backdrop blur"),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: timestamps,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for rect in rects {
                let area = PixelRect::new(rect.min_x() >> shift, rect.min_y() >> shift,
                    rect.max_x().div_ceil(1 << shift).min(size.width), rect.max_y().div_ceil(1 << shift).min(size.height));
                if !area.is_empty() {
                    pass.set_scissor_rect(area.min_x(), area.min_y(), area.width(), area.height());
                    draw(&mut pass, area);
                }
            }
        };
        let filter = |pipeline: &wgpu::RenderPipeline, source: &wgpu::BindGroup, uniform: u32, pass: &mut wgpu::RenderPass| {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[uniform * PASS_STRIDE as u32]);
            pass.draw(0..3, 0..1);
        };
        let level = |shift: u32| &self.levels[shift as usize - 2];
        let margin = self.style.margin();
        let padded_work: Vec<PixelRect> = work.iter().map(|rect| {
            PixelRect::new(
                if rect.min_x() == 0 { 0 } else { rect.min_x() + margin },
                if rect.min_y() == 0 { 0 } else { rect.min_y() + margin },
                if rect.max_x() == self.extent[0] { self.extent[0] + 2 * margin } else { rect.max_x() + margin },
                if rect.max_y() == self.extent[1] { self.extent[1] + 2 * margin } else { rect.max_y() + margin },
            )
        }).collect();
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        pass(encoder, &level(2).0, &[], &padded_work, 2, clear, timestamps, &|p, area| viewport(self, p, area));
        for shift in 3..=levels {
            pass(encoder, &level(shift).0, &[], &padded_work, shift, clear, None, &|p, _| filter(&self.down, &level(shift - 1).1, shift - 2, p));
        }
        for shift in (3..levels).rev() {
            pass(encoder, &level(shift).0, &[], &padded_work, shift, clear, None, &|p, _| filter(&self.up, &level(shift + 1).1, levels + shift - 3, p));
        }
        let finished: Vec<PixelRect> = work
            .iter()
            .map(|w| self.interior(*w))
            .filter(|i| !i.is_empty())
            .map(|i| i.expand(4, self.extent))
            .collect();
        let load = if finished.contains(&PixelRect::full(self.extent)) { clear } else { wgpu::LoadOp::Load };
        match (&self.up_bodies, &self.body) {
            (Some(up_bodies), Some((layers, _))) if write_bodies && self.body_rules.iter().any(Option::is_some) => {
                let bodies: Vec<&wgpu::TextureView> = layers.iter().map(|(view, _)| view).collect();
                pass(encoder, target, &bodies, &finished, 2, load, None, &|p, _| filter(up_bodies, &level(3).1, levels - 1, p));
            }
            _ => pass(encoder, target, &[], &finished, 2, load, None, &|p, _| filter(&self.up, &level(3).1, levels - 1, p)),
        }
    }

    pub fn bind_chrome(&mut self, device: &wgpu::Device, chrome: &wgpu::Texture) {
        if self.fill_chrome.is_none() {
            return;
        }
        if self.chrome_group.as_ref().is_none_or(|(texture, _)| texture != chrome) {
            let group = crate::bindings::group(device, "backdrop chrome", &self.chrome_layout, [
                wgpu::BindingResource::TextureView(&chrome.create_view(&Default::default())),
            ]);
            self.chrome_group = Some((chrome.clone(), group));
        }
    }

    pub fn clear_chrome(&mut self) {
        self.chrome_group = None;
    }

    pub fn chrome_ready(&self) -> bool {
        !self.drawn.is_empty()
            && self.cache.is_some()
            && self.chrome_group.is_some()
            && self.fill_chrome.as_ref().is_some_and(crate::Deferred::ready)
    }

    pub fn partition_interiors(&self, repaint: PixelRect, fused_over: &[PixelRect], cutouts: &[PixelRect]) -> [Vec<(PixelRect, InteriorFill)>; 2] {
        let split = |pieces: Vec<PixelRect>, by: PixelRect, outside: &mut Vec<PixelRect>| -> Vec<PixelRect> {
            let mut inside = Vec::with_capacity(pieces.len());
            for piece in pieces {
                inside.push(piece.intersect(by));
                outside.extend(piece.subtract(by).into_iter().filter(|r| !r.is_empty()));
            }
            inside.retain(|r| !r.is_empty());
            inside
        };
        let [mut ordinary, mut fused] = [Vec::new(), Vec::new()];
        for (interior, fill) in &self.interiors {
            let blocked_by_rail = self.rail_groups.iter().any(|g| {
                g.order > fill.order
                    && g.quads.iter().any(|&(_, q)| !rect_to_pixels(q, self.extent, 0.).intersect(*interior).is_empty())
            });
            let fused_over = if fill.strength < 1. || blocked_by_rail { &[] } else { fused_over };
            let mut rest = vec![interior.intersect(repaint)];
            rest.retain(|r| !r.is_empty());
            let mut covered = Vec::new();
            for area in fused_over {
                let mut outside = Vec::new();
                covered.extend(split(std::mem::take(&mut rest), *area, &mut outside));
                rest = outside;
            }
            for cutout in cutouts {
                let mut outside = Vec::new();
                rest.extend(split(std::mem::take(&mut covered), *cutout, &mut outside));
                covered = outside;
            }
            ordinary.extend(rest.into_iter().map(|r| (r, *fill)));
            fused.extend(covered.into_iter().map(|r| (r, *fill)));
        }
        [ordinary, fused]
    }

    fn draw_non_rail_range(
        &self,
        pass: &mut wgpu::RenderPass,
        repaint: PixelRect,
        interiors: &[(PixelRect, InteriorFill)],
        range: std::ops::Range<usize>,
    ) {
        if self.drawn.is_empty() || self.cache.is_none() || range.is_empty() {
            return;
        }
        let (faded, opaque): (Vec<_>, Vec<_>) = interiors
            .iter()
            .copied()
            .filter(|(_, fill)| range.contains(&fill.order))
            .partition(|(_, fill)| fill.strength < 1.);
        for (pipeline, interiors) in [(&self.fill, opaque), (&self.fill_faded, faded)] {
            if !interiors.is_empty() {
                pass.set_pipeline(pipeline);
                self.fill_interiors(pass, interiors, 0);
            }
        }
        pass.set_bind_group(0, &self.cache.as_ref().unwrap().1, &[0]);
        pass.set_scissor_rect(repaint.min_x(), repaint.min_y(), repaint.width(), repaint.height());
        let Some(buffer) = self.region_buffer.as_ref() else { return };
        let touches = |index: usize| {
            self.edge_areas
                .get(index)
                .is_some_and(|(area, _, order)| range.contains(order) && !area.intersect(repaint).is_empty())
        };
        let mut start = (0..self.edge_areas.len()).find(|index| touches(*index));
        if start.is_some() {
            pass.set_vertex_buffer(0, buffer.slice(..));
        }
        let mut bound = None;
        while let Some(first) = start {
            let contrast = self.edge_areas[first].1;
            let end = (first..self.edge_areas.len())
                .find(|index| !touches(*index) || self.edge_areas[*index].1 != contrast)
                .unwrap_or(self.edge_areas.len());
            if bound != Some(contrast) {
                pass.set_pipeline(if contrast { &self.region_contrast } else { &self.region });
                if contrast && let Some((_, group)) = &self.body {
                    pass.set_bind_group(1, group, &[]);
                }
                bound = Some(contrast);
            }
            pass.draw(0..6, first as u32..end as u32);
            start = (end..self.edge_areas.len()).find(|index| touches(*index));
        }
    }

    pub fn draw_regions(&self, pass: &mut wgpu::RenderPass, repaint: PixelRect, interiors: Vec<(PixelRect, InteriorFill)>) {
        self.draw_non_rail_range(pass, repaint, &interiors, 0..self.placed.len());
    }

    pub(crate) fn draw_ordered(&self, pass: &mut wgpu::RenderPass, repaint: PixelRect, interiors: Vec<(PixelRect, InteriorFill)>) {
        if self.rail_groups.is_empty() {
            self.draw_regions(pass, repaint, interiors);
            return;
        }
        let orders: Vec<usize> = self.rail_groups.iter().map(|g| g.order).collect();
        for step in build_draw_schedule(self.placed.len(), &orders) {
            match step {
                DrawStep::NonRailRange(lo, hi) => self.draw_non_rail_range(pass, repaint, &interiors, lo..hi),
                DrawStep::RailGroup(idx) => self.draw_rail_group(pass, repaint, idx, &self.rail_glass),
            }
        }
    }

    pub fn draw_regions_quarter(&self, pass: &mut wgpu::RenderPass, work_area_q: PixelRect) {
        if self.drawn.is_empty() || self.cache.is_none() || self.extent[0] == 0 || self.extent[1] == 0 {
            return;
        }
        let margin = self.style.margin();
        let padded_q = self.padded_level_size(2);
        let splits = |ext: u32, lim: u32| -> [u32; 4] {
            let m = (margin >> 2).min(lim);
            let hi = (ext + margin).saturating_sub(2).div_ceil(4).clamp(m, lim);
            [0, m, hi, lim]
        };
        let (xs, ys) = (splits(self.extent[0], padded_q[0]), splits(self.extent[1], padded_q[1]));
        let map_axis = |lo: u32, hi: u32, q: usize, ext: u32| -> (u32, u32) {
            let (p0, p1) = match q {
                0 => (margin.saturating_sub(hi), margin.saturating_sub(lo)),
                1 => (lo + margin, hi + margin),
                _ => ((2 * ext + margin).saturating_sub(hi), (2 * ext + margin).saturating_sub(lo)),
            };
            (p0.saturating_sub(2).div_ceil(4), p1.saturating_sub(2).div_ceil(4))
        };
        let cache_group = &self.cache.as_ref().unwrap().1;
        for qx in 0..3usize {
            for qy in 0..3usize {
                let band = PixelRect::new(xs[qx], ys[qy], xs[qx + 1], ys[qy + 1]).intersect(work_area_q);
                if band.is_empty() { continue; }
                let dyn_off = (QUARTER_PASS_BASE + qx as u32 * 3 + qy as u32) * PASS_STRIDE as u32;
                let interiors: Vec<(PixelRect, InteriorFill)> = self.interiors.iter()
                    .filter_map(|&(r, fill)| {
                        let (x0, x1) = map_axis(r.min_x(), r.max_x(), qx, self.extent[0]);
                        let (y0, y1) = map_axis(r.min_y(), r.max_y(), qy, self.extent[1]);
                        let hit = PixelRect::new(x0, y0, x1, y1).intersect(band);
                        (!hit.is_empty()).then_some((hit, fill))
                    })
                    .collect();
                if !interiors.is_empty() {
                    pass.set_pipeline(&self.fill_quarter);
                    self.fill_interiors(pass, interiors, dyn_off);
                }
                if let Some(buffer) = self.region_buffer.as_ref() && !self.edge_areas.is_empty() {
                    pass.set_scissor_rect(band.min_x(), band.min_y(), band.width(), band.height());
                    pass.set_bind_group(0, cache_group, &[dyn_off]);
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    let mut start = 0;
                    while start < self.edge_areas.len() {
                        let contrast = self.edge_areas[start].1;
                        let end = (start..self.edge_areas.len())
                            .find(|&index| self.edge_areas[index].1 != contrast)
                            .unwrap_or(self.edge_areas.len());
                        pass.set_pipeline(if contrast { &self.region_contrast_quarter } else { &self.region_quarter });
                        if contrast && let Some((_, group)) = &self.body {
                            pass.set_bind_group(1, group, &[]);
                        }
                        pass.draw(0..6, start as u32..end as u32);
                        start = end;
                    }
                }
            }
        }
        pass.set_scissor_rect(work_area_q.min_x(), work_area_q.min_y(), work_area_q.width(), work_area_q.height());
    }

    pub fn draw_chrome_quarter(&self, pass: &mut wgpu::RenderPass, chrome_group: &wgpu::BindGroup) {
        let Some((_, cache_group)) = &self.cache else { return };
        pass.set_pipeline(&self.chrome_quarter);
        pass.set_bind_group(0, cache_group, &[QUARTER_PASS_CENTER * PASS_STRIDE as u32]);
        pass.set_bind_group(1, chrome_group, &[]);
        pass.draw(0..3, 0..1);
    }

    pub fn draw_chrome_interiors(&self, pass: &mut wgpu::RenderPass, areas: Vec<(PixelRect, InteriorFill)>) {
        let (Some((_, chrome_group)), Some(pipeline)) = (&self.chrome_group, &self.fill_chrome) else {
            return;
        };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(1, chrome_group, &[]);
        self.fill_interiors(pass, areas, 0);
    }

    pub(crate) fn has_rails(&self) -> bool {
        !self.rail_groups.is_empty()
    }

    pub(crate) fn rail_strip_rect(&self) -> Option<(PixelRect, f32)> {
        compute_rail_strip_rect(
            &self.rail_groups,
            self.logical,
            self.extent,
            self.turns,
            RAIL_REFRACTION_MAX_PULL_DP,
        )
    }

    pub(crate) fn clear_sharp_rail(&mut self) {
        self.rail_group = None;
        self.rail_uniform_cache.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_rails(
        &mut self,
        device: &wgpu::Device,
        uploads: &mut crate::Uploads,
        encoder: &mut wgpu::CommandEncoder,
        sharp_tex: &wgpu::Texture,
        sharp_view: &wgpu::TextureView,
        valid_strip: PixelRect,
    ) -> Result<(), crate::GpuRasterError> {
        if self.rail_groups.is_empty() {
            return Ok(());
        }
        let Some((cache_tex, cache_view)) = &self.rail_cache else {
            return Ok(());
        };
        let quarter = self.level_size(2);
        let sharp_size = sharp_tex.size();
        let uniforms = build_rail_uniforms(
            &self.rail_groups,
            self.extent,
            self.turns,
            valid_strip,
            [sharp_size.width, sharp_size.height],
            quarter,
        );
        if uniforms.len() > self.rail_uniform_capacity {
            let cap = uniforms.len().next_power_of_two();
            self.rail_uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("backdrop rail glass uniform"),
                size: RAIL_UNIFORM_STRIDE * cap as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.rail_uniform_capacity = cap;
            self.rail_group = None;
            self.rail_uniform_cache.clear();
        }
        if self.rail_group.as_ref().is_none_or(|(c, s, _)| c != cache_tex || s != sharp_tex) {
            let group = crate::bindings::group(device, "backdrop rail glass", &self.rail_layout, [
                wgpu::BindingResource::TextureView(cache_view),
                wgpu::BindingResource::Sampler(&self.sampler),
                wgpu::BindingResource::TextureView(sharp_view),
                wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &self.rail_uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(RAIL_UNIFORM_SIZE),
                }),
            ]);
            self.rail_group = Some((cache_tex.clone(), sharp_tex.clone(), group));
        }
        if self.rail_uniform_cache.needs_upload(&uniforms) {
            let stride = RAIL_UNIFORM_STRIDE as usize;
            let size = std::mem::size_of::<RailGlassUniform>();
            let mut packed = vec![0u8; uniforms.len() * stride];
            for (i, u) in uniforms.iter().enumerate() {
                let bytes = unsafe {
                    std::slice::from_raw_parts((u as *const RailGlassUniform).cast::<u8>(), size)
                };
                packed[i * stride..i * stride + size].copy_from_slice(bytes);
            }
            let write = self.rail_uniform_cache.begin_upload(uniforms);
            uploads.write(encoder, &self.rail_uniform, &packed)?;
            if let Some(write) = write {
                write.track_raw(&uploads.device, encoder);
            }
        }
        Ok(())
    }

    fn draw_rail_group(
        &self,
        pass: &mut wgpu::RenderPass,
        repaint: PixelRect,
        group_idx: usize,
        pipeline: &crate::Deferred<wgpu::RenderPipeline>,
    ) {
        let Some(rail_group) = self.rail_groups.get(group_idx) else { return };
        if rail_group.quads.is_empty() || !pipeline.ready() {
            return;
        }
        let Some((_, _, group)) = &self.rail_group else { return };
        let touches = rail_group
            .quads
            .iter()
            .any(|&(_, q)| !rect_to_pixels(q, self.extent, 0.).intersect(repaint).is_empty());
        if !touches {
            return;
        }
        pass.set_scissor_rect(repaint.min_x(), repaint.min_y(), repaint.width(), repaint.height());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, group, &[(group_idx as u32) * RAIL_UNIFORM_STRIDE as u32]);
        pass.draw(0..6, 0..rail_group.quads.len() as u32);
    }

    pub(crate) fn draw_rail_shadows(&self, pass: &mut wgpu::RenderPass, repaint: PixelRect) {
        for group_idx in 0..self.rail_groups.len() {
            self.draw_rail_group(pass, repaint, group_idx, &self.rail_shadow);
        }
    }
}
