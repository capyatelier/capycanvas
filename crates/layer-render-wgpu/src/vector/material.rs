use layer_core::authored::{
    Affine64,
    text::{Gradient, GradientBox, GradientKind, GradientMix, GradientSpread},
};
use layer_core::color::RgbSpace;
use std::{collections::HashMap, sync::Arc};

#[derive(Clone, Debug)]
pub(crate) struct PlannedGradient {
    pub gradient: Arc<Gradient>,
    pub inverse: Affine64,
    pub twist: [f64; 2],
}

pub(crate) fn box_affine(box_mode: GradientBox, bounds: Option<[f64; 4]>) -> Affine64 {
    if box_mode == GradientBox::Absolute {
        return Affine64::default();
    }
    match bounds {
        Some([x0, y0, x1, y1]) if x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite() => {
            let w = if x1 > x0 { x1 - x0 } else { 1.0 };
            let h = if y1 > y0 { y1 - y0 } else { 1.0 };
            Affine64([w, 0.0, 0.0, h, x0, y0])
        }
        _ => Affine64::default(),
    }
}

pub(crate) fn gradient_inverse(
    level_from_local: Affine64,
    gradient: &Gradient,
    box_bounds: Option<[f64; 4]>,
) -> Option<Affine64> {
    let box_m = box_affine(gradient.box_mode, box_bounds);
    level_from_local
        .compose(box_m)
        .compose(gradient.transform)
        .inverse()
}

pub(crate) fn build_gradient_records(
    gradients: &[PlannedGradient],
    origin: [i64; 2],
    space: RgbSpace,
    perceptual: bool,
) -> (Vec<[u32; 4]>, Vec<u32>) {
    let mut records: Vec<[u32; 4]> = Vec::new();
    let mut offsets: Vec<u32> = Vec::with_capacity(gradients.len());
    let mut written_stops: HashMap<*const Gradient, u32> = HashMap::new();
    let ox = origin[0] as f64;
    let oy = origin[1] as f64;
    let space_code = space.shader_code();
    let srgb_to_work = (space != RgbSpace::Srgb).then(|| RgbSpace::Srgb.linear_transform(space));

    for pg in gradients {
        let start = records.len() as u32;
        offsets.push(start);
        let grad = &pg.gradient;
        let [a, b, c, d, tx, ty] = pg.inverse.0;
        let [twist_x, twist_y] = pg.twist;
        let rebased_tx = a * ox + c * oy + tx + twist_x * ox * oy;
        let rebased_ty = b * ox + d * oy + ty + twist_y * ox * oy;
        let (a, b, c, d) = (a + twist_x * oy, b + twist_y * oy, c + twist_x * ox, d + twist_y * ox);
        let (is_radial, p0, p1, r0, s) = match grad.kind {
            GradientKind::Linear { start: st, end } => {
                let dx = end[0] - st[0];
                let dy = end[1] - st[1];
                let len2 = dx * dx + dy * dy;
                let v = if len2 > 0.0 && len2.is_finite() {
                    [dx / len2, dy / len2]
                } else {
                    [0.0, 0.0]
                };
                (false, st, v, 0.0, 0.0)
            }
            GradientKind::Radial { center0, radius0, center1, radius1 } => {
                let d_vec = [center1[0] - center0[0], center1[1] - center0[1]];
                (true, center0, d_vec, radius0, radius1 - radius0)
            }
        };
        let spread_bits = match grad.spread {
            GradientSpread::Pad => 0u32,
            GradientSpread::Repeat => 1u32,
            GradientSpread::Reflect => 2u32,
        };
        let srgb_mix = grad.mix == GradientMix::Srgb;
        let has_mat = srgb_mix && srgb_to_work.is_some();
        let stop_count = grad.stops.len() as u32;
        let mut flags = u32::from(is_radial) | (spread_bits << 1) | (space_code << 6) | (stop_count << 8);
        if srgb_mix {
            flags |= 8;
        }
        if perceptual {
            flags |= 16;
        }
        if has_mat {
            flags |= 32;
        }
        let own_stops = start + 4 + if has_mat { 3 } else { 0 };
        let stop_base_rel = *written_stops.entry(Arc::as_ptr(grad)).or_insert(own_stops);

        records.push([
            (a as f32).to_bits(),
            (b as f32).to_bits(),
            (c as f32).to_bits(),
            (d as f32).to_bits(),
        ]);
        records.push([
            (rebased_tx as f32).to_bits(),
            (rebased_ty as f32).to_bits(),
            (p0[0] as f32).to_bits(),
            (p0[1] as f32).to_bits(),
        ]);
        records.push([
            (p1[0] as f32).to_bits(),
            (p1[1] as f32).to_bits(),
            (r0 as f32).to_bits(),
            (s as f32).to_bits(),
        ]);
        records.push([flags, (twist_x as f32).to_bits(), stop_base_rel, (twist_y as f32).to_bits()]);

        if let Some(mat) = srgb_to_work.filter(|_| has_mat) {
            for row in mat {
                records.push([
                    (row[0] as f32).to_bits(),
                    (row[1] as f32).to_bits(),
                    (row[2] as f32).to_bits(),
                    0,
                ]);
            }
        }

        if stop_base_rel != own_stops {
            continue;
        }
        for &(offset, color) in grad.stops.iter() {
            let [r, g, b, alpha] = if srgb_mix {
                color.encoded_in(RgbSpace::Srgb).unwrap_or([0.0; 4])
            } else {
                color.linear_in(space).unwrap_or([0.0; 4])
            };
            records.push([(offset as f32).to_bits(), 0, 0, 0]);
            records.push([
                (r * alpha).to_bits(),
                (g * alpha).to_bits(),
                (b * alpha).to_bits(),
                alpha.to_bits(),
            ]);
        }
    }
    (records, offsets)
}

pub(crate) fn append_rebased_gradients(
    out: &mut Vec<[u32; 4]>,
    records: &[[u32; 4]],
    offsets: &[u32],
    grad_base: u32,
) {
    let start = out.len();
    out.extend_from_slice(records);
    for &rel in offsets {
        out[start + rel as usize + 3][2] += grad_base;
    }
}
