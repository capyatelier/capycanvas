use ctk::{CornerRadii, EdgeInsets, WindowInsets};
use ctk_runtime::state::{PresentedHitSnapshot, ShellLayout, SurfaceSize};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RawInsets {
    pub(crate) safe_area_px: [f32; 4],
    pub(crate) cutout_px: [f32; 4],
    pub(crate) system_bars_px: [f32; 4],
    pub(crate) keyboard_px: f32,
    pub(crate) corners_px: [f32; 4],
    pub(crate) system_gestures_px: [f32; 4],
    pub(crate) system_bars_visible: bool,
    pub(crate) status_bar_top_px: f32,
}

pub(crate) fn window_insets(raw: RawInsets, scale: f64) -> WindowInsets {
    let logical = |px: f32| (f64::from(px.max(0.0)) / scale.max(0.5)) as f32;
    let edges = |[top, right, bottom, left]: [f32; 4]| EdgeInsets {
        top: logical(top),
        right: logical(right),
        bottom: logical(bottom),
        left: logical(left),
    };
    let [top_left, top_right, bottom_right, bottom_left] = raw.corners_px;
    WindowInsets {
        safe_area: edges(raw.safe_area_px),
        titlebar_controls: EdgeInsets::default(),
        cutout: edges(raw.cutout_px),
        system_bars: edges(raw.system_bars_px),
        keyboard: EdgeInsets { bottom: logical(raw.keyboard_px), ..EdgeInsets::default() },
        system_gestures: edges(raw.system_gestures_px),
        corners: CornerRadii {
            top_left: logical(top_left),
            top_right: logical(top_right),
            bottom_right: logical(bottom_right),
            bottom_left: logical(bottom_left),
        },
        system_bars_visible: raw.system_bars_visible,
        status_bar_top: logical(raw.status_bar_top_px),
    }
}

pub(crate) fn exclusion_coords(rects: impl IntoIterator<Item = [f32; 4]>, scale: f64) -> Vec<i32> {
    let scale = scale.max(0.5);
    let mut coords = Vec::new();
    for [x, y, width, height] in rects {
        if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let left = (f64::from(x) * scale).floor() as i32;
        let top = (f64::from(y) * scale).floor() as i32;
        let right = (f64::from(x + width) * scale).ceil() as i32;
        let bottom = (f64::from(y + height) * scale).ceil() as i32;
        if right > left && bottom > top {
            coords.extend_from_slice(&[left, top, right, bottom]);
        }
    }
    coords
}

fn clip_coords(coords: &mut Vec<i32>, extent: [u32; 2]) {
    let [max_x, max_y] = extent.map(|n| i32::try_from(n).unwrap_or(i32::MAX));
    let mut kept = 0;
    for start in (0..coords.len()).step_by(4) {
        let [left, right] = [coords[start], coords[start + 2]].map(|x| x.clamp(0, max_x));
        let [top, bottom] = [coords[start + 1], coords[start + 3]].map(|y| y.clamp(0, max_y));
        if right > left && bottom > top {
            coords[kept..kept + 4].copy_from_slice(&[left, top, right, bottom]);
            kept += 4;
        }
    }
    coords.truncate(kept);
}

#[derive(Default)]
pub(crate) struct AdjustmentBoundsProducer {
    last_sampled: Option<(u64, u64, u64)>,
    last_sent: Option<(u64, Vec<i32>)>,
}

impl AdjustmentBoundsProducer {
    pub(crate) fn offer(&mut self, snapshot: &PresentedHitSnapshot, layout: &ShellLayout) -> Option<Vec<i32>> {
        let generation = snapshot.geometry_generation;
        let (SurfaceSize::Logical(size) | SurfaceSize::Physical(size)) = layout.size;
        if !layout.configured || size.contains(&0) || generation == 0 || generation != layout.geometry_epoch || generation < layout.turned_at {
            return None;
        }
        let sampled = Some((generation, snapshot.scene_seq, snapshot.sample_seq));
        if self.last_sampled == sampled { return None; }
        self.last_sampled = sampled;
        let viewport = snapshot.viewport.unwrap_or_else(|| {
            let [width, height] = layout.logical_size();
            ctk_scene::Size::new(width as f32, height as f32)
        });
        let rects = snapshot.regions.live_adjustment_bounds(viewport, &snapshot.scroll_hits, &snapshot.transform_offsets);
        let mut coords = exclusion_coords(rects.iter().map(|r| [r.x, r.y, r.width, r.height]), layout.scale);
        clip_coords(&mut coords, layout.physical_extent());
        if self.last_sent.as_ref().is_some_and(|(sent_generation, sent)| *sent_generation == generation && *sent == coords) {
            return None;
        }
        self.last_sent = Some((generation, coords.clone()));
        Some(coords)
    }
}

#[cfg(test)]
mod tests {
    use super::RawInsets;

    #[test]
    fn mob_7_full_bleed_portrait_insets_become_logical_window_insets() {
        let insets = super::window_insets(
            RawInsets {
                safe_area_px: [96.0, 0.0, 48.0, 0.0],
                cutout_px: [80.0, 0.0, 0.0, 0.0],
                system_bars_px: [96.0, 0.0, 48.0, 0.0],
                keyboard_px: 840.0,
                corners_px: [96.0, 96.0, 64.0, -4.0],
                system_gestures_px: [16.0, 48.0, 48.0, 48.0],
                system_bars_visible: true,
                status_bar_top_px: 96.0,
            },
            2.0,
        );
        assert_eq!(insets.safe_area, ctk::EdgeInsets { top: 48.0, right: 0.0, bottom: 24.0, left: 0.0 });
        assert_eq!(insets.cutout, ctk::EdgeInsets { top: 40.0, right: 0.0, bottom: 0.0, left: 0.0 });
        assert_eq!(insets.system_bars, ctk::EdgeInsets { top: 48.0, right: 0.0, bottom: 24.0, left: 0.0 });
        assert_eq!(insets.keyboard, ctk::EdgeInsets { bottom: 420.0, ..Default::default() });
        assert_eq!(insets.system_gestures, ctk::EdgeInsets { top: 8.0, right: 24.0, bottom: 24.0, left: 24.0 });
        assert!(insets.system_bars_visible);
        assert_eq!(insets.status_bar_top, 48.0);
        assert_eq!(insets.corners.to_array(), [48.0, 48.0, 32.0, 0.0]);

        let hidden_zen = super::window_insets(
            RawInsets {
                safe_area_px: [80.0, 0.0, 0.0, 0.0],
                cutout_px: [80.0, 0.0, 0.0, 0.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [96.0, 96.0, 64.0, 64.0],
                system_gestures_px: [0.0, 48.0, 48.0, 48.0],
                system_bars_visible: false,
                status_bar_top_px: 96.0,
            },
            2.0,
        );
        assert!(!hidden_zen.system_bars_visible);
        assert_eq!(hidden_zen.system_bars, ctk::EdgeInsets::default());
        assert_eq!(hidden_zen.status_bar_top, 48.0);
    }

    #[test]
    fn full_bleed_landscape_cutout_insets_preserve_side_cutouts_when_bars_hidden() {
        let left_cutout = super::window_insets(
            RawInsets {
                safe_area_px: [0.0, 0.0, 0.0, 96.0],
                cutout_px: [0.0, 0.0, 0.0, 96.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [72.0, 72.0, 72.0, 72.0],
                system_gestures_px: [0.0, 72.0, 48.0, 96.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            3.0,
        );
        assert_eq!(left_cutout.safe_area, ctk::EdgeInsets { top: 0.0, right: 0.0, bottom: 0.0, left: 32.0 });
        assert_eq!(left_cutout.cutout, ctk::EdgeInsets { top: 0.0, right: 0.0, bottom: 0.0, left: 32.0 });
        assert_eq!(left_cutout.system_bars, ctk::EdgeInsets::default());
        assert!(!left_cutout.system_bars_visible);
        assert_eq!(left_cutout.status_bar_top, 24.0);

        let right_cutout = super::window_insets(
            RawInsets {
                safe_area_px: [0.0, 96.0, 0.0, 0.0],
                cutout_px: [0.0, 96.0, 0.0, 0.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [72.0, 72.0, 72.0, 72.0],
                system_gestures_px: [0.0, 96.0, 48.0, 72.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            3.0,
        );
        assert_eq!(right_cutout.safe_area, ctk::EdgeInsets { top: 0.0, right: 32.0, bottom: 0.0, left: 0.0 });
        assert_eq!(right_cutout.cutout, ctk::EdgeInsets { top: 0.0, right: 32.0, bottom: 0.0, left: 0.0 });
    }

    #[test]
    fn exclusion_coords_scale_to_physical_pixel_bounds_and_drop_empty_rects() {
        let coords = super::exclusion_coords(
            [[0.0, 100.2, 48.0, 48.3], [10.0, 20.0, 0.0, 30.0], [f32::NAN, 0.0, 10.0, 10.0]],
            2.5,
        );
        assert_eq!(coords, vec![0, 250, 120, 372]);
    }

    #[test]
    fn android_bars_visible_ignores_status_bars_so_rails_keep_full_exclusions() {
        let shell_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkShell.kt");
        let shell_src = std::fs::read_to_string(shell_path).expect("read CtkShell.kt");
        let start = shell_src.find("val barsVisible =").expect("barsVisible declaration");
        let end = shell_src[start..].find("nativeSample(").expect("nativeSample call") + start;
        let expr = &shell_src[start..end];
        assert!(expr.contains("navigationBars()"), "barsVisible must check navigationBars(): {expr}");
        assert!(expr.contains("ime()"), "barsVisible must check ime(): {expr}");
        assert!(!expr.contains("statusBars()"), "barsVisible must not include statusBars(): {expr}");

        let status_only = super::window_insets(
            RawInsets {
                safe_area_px: [72.0, 0.0, 48.0, 0.0],
                cutout_px: [64.0, 0.0, 0.0, 0.0],
                system_bars_px: [72.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [88.0, 88.0, 88.0, 88.0],
                system_gestures_px: [0.0, 48.0, 48.0, 48.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            2.0,
        );
        assert!(!status_only.system_bars_visible);
        assert_eq!(status_only.system_bars.top, 36.0);
        assert_eq!(status_only.status_bar_top, 36.0);
    }

    #[test]
    fn adjustment_bounds_producer_projects_once_per_sample_and_resends_only_for_new_pixels_or_a_new_generation() {
        use ctk_runtime::state::{PresentedHitSnapshot, ShellLayout, SurfaceSize};
        use ctk_scene::{ClipShape, CornerCurve, HitMask, HitPointerFilter, HitRegionBuilder, Radii, Rect, ScrollNode, ScrollTree, ShapeKind, Size, SyncedScrollOffset, TransformClipBand, TransformId, TransformTree};
        use std::sync::Arc;

        let mut scrolls = ScrollTree::new();
        let scroll_id = scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new([0.0, 0.0]),
            content_size: Size::new(200.0, 200.0),
            viewport_size: Size::new(80.0, 90.0),
            transform: TransformId::ROOT,
        });
        let mut transforms = TransformTree::new();
        let inner = transforms.push(Some(TransformId::ROOT), [10.0, 20.0], [1.5, 1.25]);
        let outer = transforms.push(Some(inner), [0.0, 0.0], [1.0, 1.0]);

        let mut builder = HitRegionBuilder::new(CornerCurve::SQUIRCLE);
        builder.push(Rect::new(0.0, 0.0, 100.0, 100.0), true, None);
        let round = builder.push_shaped(Rect::new(20.0, 40.0, 30.0, 40.0), ShapeKind::Circle, Radii::uniform(15.0), true, Some(scroll_id));
        builder.set_mask(round, HitMask::OutsideCircle { center: [15.0, 20.0], radius: 6.0 });
        let mouse_only = builder.push(Rect::new(1.0, 1.0, 10.0, 10.0), true, None);
        builder.set_pointer_filter(mouse_only, HitPointerFilter::MouseOnly);
        let band = |transform, clip, scale, point_only| TransformClipBand { start: 1, end: 2, transform, clip: Some(ClipShape::rect(clip)), scale, point_only };
        let mut regions = builder.build()
            .with_scroll_viewports(vec![(scroll_id, Rect::new(0.0, 0.0, 80.0, 90.0), [0.0, 0.0])])
            .with_transform_bands(vec![
                (band(inner, Rect::new(0.0, 0.0, 200.0, 200.0), [1.5, 1.25], false), [10.0, 20.0]),
                (band(outer, Rect::new(40.0, 30.0, 35.0, 70.0), [1.0, 1.0], true), [0.0, 0.0]),
            ]);
        for region in &mut Arc::make_mut(&mut regions.0)[1..=2] {
            region.live_adjustment = true;
        }
        let sliders = Arc::new(regions);
        let nothing = Arc::new(HitRegionBuilder::new(CornerCurve::SQUIRCLE).build());

        let layout = |generation: u64, turned_at: u64, extent: [u32; 2]| ShellLayout {
            geometry_epoch: generation,
            turned_at,
            size: SurfaceSize::Physical(extent),
            scale: 2.25,
            configured: true,
            ..ShellLayout::default()
        };
        let sample = |generation: u64, scene_seq: u64, sample_seq: u64, outer_x: f32, regions: &Arc<ctk_scene::HitTestRegions>| {
            let mut snapshot = PresentedHitSnapshot::default();
            snapshot.scene_seq = scene_seq;
            snapshot.sample_seq = sample_seq;
            snapshot.presentation_id = scene_seq;
            snapshot.regions = Arc::clone(regions);
            snapshot.viewport = Some(Size::new(72.0, 85.0));
            snapshot.geometry_generation = generation;
            snapshot.scroll_hits = Arc::from([(scroll_id, Rect::new(10.0, 20.0, 40.0, 50.0), [5.0, -10.0])]);
            snapshot.transform_offsets = Arc::from([(inner, [4.0, 6.0]), (outer, [outer_x, -3.0])]);
            snapshot
        };

        let mut producer = super::AdjustmentBoundsProducer::default();
        let first = layout(1, 0, [162, 190]);
        for rejected in [
            ShellLayout { configured: false, ..first.clone() },
            layout(1, 0, [0, 190]),
            layout(1, 2, [162, 190]),
            layout(2, 0, [162, 190]),
        ] {
            assert_eq!(producer.offer(&sample(1, 1, 1, 2.0, &sliders), &rejected), None);
        }
        assert_eq!(producer.offer(&sample(0, 1, 1, 2.0, &sliders), &layout(0, 0, [162, 190])), None);

        assert_eq!(producer.offer(&sample(1, 1, 1, 2.0, &sliders), &first), Some(vec![97, 91, 162, 190]));
        for _ in 1..100 {
            assert_eq!(producer.offer(&sample(1, 1, 1, 2.0, &nothing), &first), None, "a sample that was already projected is never walked again");
        }
        assert_eq!(producer.offer(&sample(1, 1, 2, 2.01, &sliders), &first), None, "equal pixels are not sent again");
        assert_eq!(producer.offer(&sample(1, 1, 2, 2.0, &nothing), &first), None, "equal pixels still count as projected");
        assert_eq!(producer.offer(&sample(1, 1, 3, 12.0, &sliders), &first), Some(vec![120, 91, 162, 190]), "the same scene can move");

        assert_eq!(producer.offer(&sample(1, 2, 4, 2.0, &nothing), &first), Some(vec![]), "removing every slider is sent");
        assert_eq!(producer.offer(&sample(1, 2, 5, 2.0, &nothing), &first), None);
        assert_eq!(producer.offer(&sample(1, 3, 6, 2.0, &sliders), &first), Some(vec![97, 91, 162, 190]));

        let second = layout(2, 0, [162, 190]);
        assert_eq!(producer.offer(&sample(1, 3, 7, 2.0, &sliders), &second), None, "the old generation no longer matches");
        assert_eq!(producer.offer(&sample(2, 3, 7, 2.0, &sliders), &second), Some(vec![97, 91, 162, 190]), "a new generation resends equal pixels");
        assert_eq!(producer.offer(&sample(2, 3, 8, 2.0, &sliders), &second), None);

        assert_eq!(producer.offer(&sample(2, 3, 9, 12.0, &sliders), &layout(2, 3, [162, 190])), None, "a revoked view sends nothing");
        let rebound = layout(4, 4, [162, 192]);
        assert_eq!(producer.offer(&sample(4, 4, 10, 2.0, &sliders), &rebound), Some(vec![97, 91, 162, 192]), "a rebind sends its own bounds");
    }

    #[test]
    fn clipped_coords_stay_inside_the_view_and_drop_what_is_outside() {
        let mut coords = vec![-10, 10, 50, 90, 500, 10, 550, 80, 350, 550, 450, 650];
        super::clip_coords(&mut coords, [400, 600]);
        assert_eq!(coords, [0, 10, 50, 90, 350, 550, 400, 600]);
    }
}
