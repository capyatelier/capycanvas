pub(crate) const NATIVE_TRANSFORM_IDENTITY: i32 = 0;
pub(crate) const NATIVE_TRANSFORM_ROT_180: i32 = 3;
pub(crate) const NATIVE_TRANSFORM_ROT_90: i32 = 4;

pub(crate) const FLAG_ATTACH_HIERARCHY: i64 = 1 << 0;
pub(crate) const FLAG_RESIZE_CANVAS: i64 = 1 << 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerGeometry {
    pub(crate) dst: [i32; 4],
    pub(crate) transform: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TwoParentPlacement {
    pub(crate) natural_extent: [u32; 2],
    pub(crate) inner: LayerGeometry,
    pub(crate) outer: LayerGeometry,
}

pub(crate) fn compute_two_parent_placement(
    physical: [u32; 2],
    root_origin: [i32; 2],
    quarter_turns: u32,
) -> TwoParentPlacement {
    let q = quarter_turns % 4;
    let nat = ctk_scene::physical_to_buffer_extent(physical, q);
    let (nw, nh) = (nat[0] as i32, nat[1] as i32);
    let (vw, vh) = (physical[0] as i32, physical[1] as i32);
    let [rx, ry] = root_origin;
    let inner = if q % 2 == 1 {
        LayerGeometry {
            dst: [-nh, nw, nw - nh, nw + nh],
            transform: NATIVE_TRANSFORM_ROT_90,
        }
    } else {
        LayerGeometry {
            dst: [0, 0, nw, nh],
            transform: NATIVE_TRANSFORM_IDENTITY,
        }
    };
    let outer = LayerGeometry {
        dst: [rx, ry, rx + vw, ry + vh],
        transform: if q >= 2 { NATIVE_TRANSFORM_ROT_180 } else { NATIVE_TRANSFORM_IDENTITY },
    };
    TwoParentPlacement { natural_extent: nat, inner, outer }
}

pub(crate) fn pack_placement_command(
    generation: u64,
    attach_hierarchy: bool,
    resize_canvas: bool,
    placement: TwoParentPlacement,
) -> [i64; 14] {
    let flags = (if attach_hierarchy { FLAG_ATTACH_HIERARCHY } else { 0 })
        | (if resize_canvas { FLAG_RESIZE_CANVAS } else { 0 });
    [
        generation as i64,
        flags,
        i64::from(placement.natural_extent[0]),
        i64::from(placement.natural_extent[1]),
        i64::from(placement.inner.transform),
        i64::from(placement.inner.dst[0]),
        i64::from(placement.inner.dst[1]),
        i64::from(placement.inner.dst[2]),
        i64::from(placement.inner.dst[3]),
        i64::from(placement.outer.transform),
        i64::from(placement.outer.dst[0]),
        i64::from(placement.outer.dst[1]),
        i64::from(placement.outer.dst[2]),
        i64::from(placement.outer.dst[3]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE_TRANSFORM_ROT_270: i32 = 7;

    #[derive(Clone, Copy, Debug)]
    struct LegacySurfaceFlingerLayer {
        m00: f32,
        m01: f32,
        m10: f32,
        m11: f32,
        tx: f32,
        ty: f32,
        crop: [f32; 4],
        attached: bool,
    }

    impl Default for LegacySurfaceFlingerLayer {
        fn default() -> Self {
            Self {
                m00: 1.0,
                m01: 0.0,
                m10: 0.0,
                m11: 1.0,
                tx: 0.0,
                ty: 0.0,
                crop: [0.0; 4],
                attached: true,
            }
        }
    }

    impl LegacySurfaceFlingerLayer {
        fn dsdx(&self) -> f32 { self.m00 }
        fn dtdx(&self) -> f32 { self.m01 }
        fn dtdy(&self) -> f32 { self.m10 }
        fn dsdy(&self) -> f32 { self.m11 }

        fn set_matrix_legacy(&mut self, dsdx: f32, dtdx: f32, dtdy: f32, dsdy: f32) {
            if self.dsdx() == dsdx && self.dtdx() == dtdx && self.dtdy() == dtdy && self.dsdy() == dsdy {
                return;
            }
            self.m00 = dsdx;
            self.m01 = dtdy;
            self.m10 = dtdx;
            self.m11 = dsdy;
        }

        fn apply_set_geometry(&mut self, src_size: [u32; 2], geom: LayerGeometry) {
            let src = [0, 0, src_size[0] as i32, src_size[1] as i32];
            let src_w = src[2] as f32;
            let src_h = src[3] as f32;
            let dst_w = (geom.dst[2] - geom.dst[0]) as f32;
            let dst_h = (geom.dst[3] - geom.dst[1]) as f32;
            let sx = dst_w / src_w;
            let sy = dst_h / src_h;
            let (l, t) = (geom.dst[0] as f32, geom.dst[1] as f32);
            let (dsdx, dtdx, dtdy, dsdy, px, py) = match geom.transform {
                NATIVE_TRANSFORM_IDENTITY => (sx, 0.0, 0.0, sy, l, t),
                NATIVE_TRANSFORM_ROT_180 => (-sx, 0.0, 0.0, -sy, l + src_w, t + src_h),
                NATIVE_TRANSFORM_ROT_90 => (0.0, -sy, sx, 0.0, l + src_h, t),
                NATIVE_TRANSFORM_ROT_270 => (0.0, sy, -sx, 0.0, l, t + src_w),
                other => panic!("unexpected native transform {other}"),
            };
            self.crop = src.map(|v| v as f32);
            self.set_matrix_legacy(dsdx, dtdx, dtdy, dsdy);
            self.tx = px;
            self.ty = py;
        }

        fn map_point(&self, [x, y]: [f32; 2]) -> Option<[f32; 2]> {
            let eps = 1e-3;
            if !self.attached
                || x < self.crop[0] - eps
                || x > self.crop[2] + eps
                || y < self.crop[1] - eps
                || y > self.crop[3] + eps
            {
                return None;
            }
            Some([
                self.m00 * x + self.m01 * y + self.tx,
                self.m10 * x + self.m11 * y + self.ty,
            ])
        }
    }

    fn renderer_buffer_to_logical(nat: [u32; 2], q: u32, [x, y]: [f32; 2]) -> [f32; 2] {
        let [w, h] = [nat[0] as f32, nat[1] as f32];
        match q % 4 {
            0 => [x, y],
            1 => [y, w - x],
            2 => [w - x, h - y],
            3 => [h - y, x],
            _ => unreachable!(),
        }
    }

    fn assert_composed_matches(
        inner: &LegacySurfaceFlingerLayer,
        outer: &LegacySurfaceFlingerLayer,
        nat: [u32; 2],
        root_origin: [i32; 2],
        q: u32,
        label: &str,
    ) {
        let [nw, nh] = [nat[0] as f32, nat[1] as f32];
        let [rx, ry] = [root_origin[0] as f32, root_origin[1] as f32];
        let landmarks = [
            [0.0, 0.0],
            [nw, 0.0],
            [0.0, nh],
            [nw, nh],
            [nw * 0.25, nh * 0.7],
            [nw * 0.8, nh * 0.15],
        ];
        for pt in landmarks {
            let mid = inner.map_point(pt).unwrap_or_else(|| panic!("{label}: inner clipped {pt:?}"));
            let got = outer.map_point(mid).unwrap_or_else(|| panic!("{label}: outer clipped {mid:?} (from {pt:?})"));
            let [lx, ly] = renderer_buffer_to_logical(nat, q, pt);
            let expected = [rx + lx, ry + ly];
            assert!(
                (got[0] - expected[0]).abs() < 1e-3 && (got[1] - expected[1]).abs() < 1e-3,
                "{label}: q={q} pt={pt:?} got={got:?} expected={expected:?}",
            );
        }
        let p0 = outer.map_point(inner.map_point([0.0, 0.0]).unwrap()).unwrap();
        let px = outer.map_point(inner.map_point([1.0, 0.0]).unwrap()).unwrap();
        let py = outer.map_point(inner.map_point([0.0, 1.0]).unwrap()).unwrap();
        let ux = [px[0] - p0[0], px[1] - p0[1]];
        let uy = [py[0] - p0[0], py[1] - p0[1]];
        let det = ux[0] * uy[1] - ux[1] * uy[0];
        let dot = ux[0] * uy[0] + ux[1] * uy[1];
        assert!((det - 1.0).abs() < 1e-3, "{label}: det={det}");
        assert!(dot.abs() < 1e-3, "{label}: dot={dot}");
        assert!(((ux[0] * ux[0] + ux[1] * ux[1]) - 1.0).abs() < 1e-3, "{label}: |ux|");
        assert!(((uy[0] * uy[0] + uy[1] * uy[1]) - 1.0).abs() < 1e-3, "{label}: |uy|");
    }

    #[test]
    fn single_parent_odd_flip_fails_on_legacy_surfaceflinger_model() {
        let (nw, nh) = (1080, 2280);
        let single = |q: u32| match q % 4 {
            1 => LayerGeometry { dst: [-nh, nw, nw - nh, nw + nh], transform: NATIVE_TRANSFORM_ROT_90 },
            3 => LayerGeometry { dst: [nh, -nw, nh + nw, nh - nw], transform: NATIVE_TRANSFORM_ROT_270 },
            _ => unreachable!(),
        };
        let mut layer = LegacySurfaceFlingerLayer::default();
        layer.apply_set_geometry([nw as u32, nh as u32], single(1));
        assert_eq!(layer.map_point([100.0, 200.0]), Some([200.0, 980.0]));

        layer.apply_set_geometry([nw as u32, nh as u32], single(3));
        let broken = layer.map_point([100.0, 200.0]).unwrap();
        let expected = renderer_buffer_to_logical([nw as u32, nh as u32], 3, [100.0, 200.0]);
        assert!(
            (broken[0] - expected[0]).abs() > 100.0 || (broken[1] - expected[1]).abs() > 100.0,
            "legacy BufferStateLayer::setMatrix guard must drop direct 1->3 matrix change on a single layer: got={broken:?} expected={expected:?}",
        );
    }

    #[test]
    fn two_parents_pass_all_16_ordered_rotation_pairs_coalesced_rebind_and_resize() {
        for (nat, root_origin) in [([1080, 2280], [0, 0]), ([2560, 1600], [24, 60])] {
            let physical_for = |q: u32| if q % 2 == 1 { [nat[1], nat[0]] } else { nat };

            for q_from in 0..4u32 {
                for q_to in 0..4u32 {
                    let mut inner = LegacySurfaceFlingerLayer::default();
                    let mut outer = LegacySurfaceFlingerLayer::default();
                    let phys_from = physical_for(q_from);
                    let p_from = compute_two_parent_placement(phys_from, root_origin, q_from);
                    inner.apply_set_geometry(p_from.natural_extent, p_from.inner);
                    outer.apply_set_geometry(phys_from, p_from.outer);
                    assert_composed_matches(&inner, &outer, nat, root_origin, q_from, &format!("pair {q_from}->{q_to} start"));

                    let phys_to = physical_for(q_to);
                    let p_to = compute_two_parent_placement(phys_to, root_origin, q_to);
                    assert_eq!(p_to.natural_extent, nat, "pure turn preserves natural buffer extent");
                    inner.apply_set_geometry(p_to.natural_extent, p_to.inner);
                    outer.apply_set_geometry(phys_to, p_to.outer);
                    assert_composed_matches(&inner, &outer, nat, root_origin, q_to, &format!("pair {q_from}->{q_to} end"));
                }
            }

            for (start, skipped, end) in [(1u32, 0u32, 3u32), (3u32, 2u32, 1u32)] {
                let mut inner = LegacySurfaceFlingerLayer::default();
                let mut outer = LegacySurfaceFlingerLayer::default();
                let phys_start = physical_for(start);
                let p_start = compute_two_parent_placement(phys_start, root_origin, start);
                inner.apply_set_geometry(p_start.natural_extent, p_start.inner);
                outer.apply_set_geometry(phys_start, p_start.outer);

                let _p_skipped = compute_two_parent_placement(physical_for(skipped), root_origin, skipped);
                let phys_end = physical_for(end);
                let p_end = compute_two_parent_placement(phys_end, root_origin, end);
                inner.apply_set_geometry(p_end.natural_extent, p_end.inner);
                outer.apply_set_geometry(phys_end, p_end.outer);
                assert_composed_matches(&inner, &outer, nat, root_origin, end, &format!("coalesced {start}->{skipped}->{end}"));
            }

            for (before, after) in [(1u32, 3u32), (3u32, 1u32)] {
                let mut inner = LegacySurfaceFlingerLayer::default();
                let mut outer = LegacySurfaceFlingerLayer::default();
                let phys_before = physical_for(before);
                let p_before = compute_two_parent_placement(phys_before, root_origin, before);
                inner.apply_set_geometry(p_before.natural_extent, p_before.inner);
                outer.apply_set_geometry(phys_before, p_before.outer);
                outer.attached = false;
                let phys_after = physical_for(after);
                let p_after = compute_two_parent_placement(phys_after, root_origin, after);
                outer.attached = true;
                inner.apply_set_geometry(p_after.natural_extent, p_after.inner);
                outer.apply_set_geometry(phys_after, p_after.outer);
                assert_composed_matches(&inner, &outer, nat, root_origin, after, &format!("rebind {before}->{after}"));
            }

            for q in 0..4u32 {
                let mut inner = LegacySurfaceFlingerLayer::default();
                let mut outer = LegacySurfaceFlingerLayer::default();
                let phys0 = physical_for(q);
                let p0 = compute_two_parent_placement(phys0, root_origin, q);
                inner.apply_set_geometry(p0.natural_extent, p0.inner);
                outer.apply_set_geometry(phys0, p0.outer);
                let resized_nat = [nat[0] / 2, nat[1] - 200];
                let resized_phys = if q % 2 == 1 { [resized_nat[1], resized_nat[0]] } else { resized_nat };
                let p1 = compute_two_parent_placement(resized_phys, root_origin, q);
                assert_eq!(p1.natural_extent, resized_nat);
                inner.apply_set_geometry(p1.natural_extent, p1.inner);
                outer.apply_set_geometry(resized_phys, p1.outer);
                assert_composed_matches(&inner, &outer, resized_nat, root_origin, q, &format!("resize q={q}"));
            }
        }
    }
}
