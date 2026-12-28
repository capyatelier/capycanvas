use accesskit::{Affine, NodeId, TreeUpdate};
use ctk::{PlacementRequest, TiledEdges, WindowControlShape, WindowConventions, place_anchored};
use ctk_scene::{Rect, Size};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleInstance {
    pub window_class: String,
    pub open_paths_tag: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HandOff {
    Primary,
    Forwarded,
    Unanswered,
}

pub(crate) const HAND_OFF_LIMIT_MS: u64 = 60_000;
pub(crate) const HAND_OFF_RETRY_MS: u32 = 100;

pub(crate) fn hand_off(
    mut elapsed_ms: impl FnMut() -> u64,
    mut claim_within: impl FnMut(u32) -> bool,
    mut forward: impl FnMut() -> bool,
) -> HandOff {
    let mut wait = 0;
    while elapsed_ms() < HAND_OFF_LIMIT_MS {
        if claim_within(wait) {
            return HandOff::Primary;
        }
        if forward() {
            return HandOff::Forwarded;
        }
        wait = HAND_OFF_RETRY_MS;
    }
    HandOff::Unanswered
}

pub(crate) fn encode_open_paths_payload(paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_empty() {
            continue;
        }
        let bytes = path.as_bytes();
        let len = bytes.len() as u32;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(bytes);
    }
    out
}

pub(crate) fn decode_open_paths_payload(bytes: &[u8]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    while offset + 4 <= bytes.len() {
        let len = u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ]) as usize;
        offset += 4;
        if offset + len > bytes.len() {
            break;
        }
        if let Ok(text) = std::str::from_utf8(&bytes[offset..offset + len])
            && !text.is_empty()
        {
            out.push(PathBuf::from(text));
        }
        offset += len;
    }
    out
}

pub(crate) fn normalize_pen_pressure(raw: u32, has_pressure: bool) -> f32 {
    if !has_pressure {
        return 1.0;
    }
    (raw.min(1024) as f32) / 1024.0
}

pub(crate) fn tilt_deg_to_rad(deg: i32) -> f32 {
    (deg.clamp(-90, 90) as f32).to_radians()
}

pub(crate) fn rotation_deg_to_rad(deg: u32) -> f32 {
    ((deg % 360) as f32).to_radians()
}

pub(crate) fn place_popup_logical(
    anchor_rect: [f32; 4],
    logical_size: [u32; 2],
    viewport: [u32; 2],
) -> [f32; 4] {
    let placed = place_anchored(PlacementRequest::new(
        Rect::new(anchor_rect[0], anchor_rect[1], anchor_rect[2], anchor_rect[3]),
        Size::new(logical_size[0].max(1) as f32, logical_size[1].max(1) as f32),
        Rect::new(0.0, 0.0, viewport[0].max(1) as f32, viewport[1].max(1) as f32),
    ))
    .rect;
    [placed.x, placed.y, placed.width, placed.height]
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TooltipVisualState {
    open: bool,
}

impl TooltipVisualState {
    pub(crate) fn place(&mut self, size: [f32; 2], open: bool) -> [f32; 2] {
        self.open = open;
        if open { [size[0].max(0.0), size[1].max(0.0)] } else { [0.0, 0.0] }
    }

    pub(crate) fn render_clip(&self, width: f32, height: f32) -> Option<[f32; 2]> {
        self.open.then(|| [width.max(0.0), height.max(0.0)])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FramelessInsets {
    pub side: i32,
    pub bottom: i32,
}

impl FramelessInsets {
    pub(crate) fn outer_for_client(self, [left, top, right, bottom]: [i32; 4]) -> [i32; 4] {
        [left - self.side, top, right + self.side, bottom + self.bottom]
    }

    pub(crate) fn default_outer(self, requested_client: [i32; 2], work: [i32; 4]) -> [i32; 4] {
        let frame = [2 * self.side, self.bottom];
        let [width, height] = [0, 1].map(|axis| {
            let extent = work[axis + 2] - work[axis];
            (requested_client[axis].min(extent * DEFAULT_WORK_AREA_PERCENT / 100) + frame[axis]).min(extent)
        });
        let left = work[0] + (work[2] - work[0] - width) / 2;
        let top = work[1] + (work[3] - work[1] - height) / 2;
        [left, top, left + width, top + height]
    }

    pub(crate) fn restored_origin_under_pointer(self, pointer: [i32; 2], maximized_local: [i32; 2], maximized_width: i32, restored_outer_width: i32) -> [i32; 2] {
        let restored_width = i64::from(restored_outer_width - 2 * self.side);
        let along = i64::from(maximized_local[0]) * restored_width / i64::from(maximized_width.max(1));
        [pointer[0] - along as i32 - self.side, pointer[1] - maximized_local[1]]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContactMove {
    pub pointer_id: u32,
    grab: Option<[i32; 2]>,
}

impl ContactMove {
    pub(crate) fn new(pointer_id: u32) -> Self {
        Self { pointer_id, grab: None }
    }

    pub(crate) fn grab_at(&mut self, pointer: [i32; 2], window_origin: [i32; 2]) {
        self.grab = Some([pointer[0] - window_origin[0], pointer[1] - window_origin[1]]);
    }

    pub(crate) fn window_origin(self, pointer: [i32; 2]) -> Option<[i32; 2]> {
        self.grab.map(|grab| [pointer[0] - grab[0], pointer[1] - grab[1]])
    }
}

const DEFAULT_WORK_AREA_PERCENT: i32 = 80;

const DWM_ROUND_CORNER_RADIUS: f32 = 8.0;

pub(crate) fn dwm_window_conventions(dwm_rounds: bool) -> WindowConventions {
    WindowConventions { corner_radius: if dwm_rounds { DWM_ROUND_CORNER_RADIUS } else { 0.0 }, controls: WindowControlShape::Caption, outline: false }
}

pub(crate) fn arranged_edges(arranged: bool) -> TiledEdges {
    TiledEdges { left: arranged, right: arranged, top: arranged, bottom: arranged }
}

pub(crate) fn fills_monitor(requested_client: [i32; 2], monitor: [i32; 4]) -> bool {
    requested_client[0] >= monitor[2] - monitor[0] && requested_client[1] >= monitor[3] - monitor[1]
}

pub(crate) fn fit_to_work_area(outer: [i32; 4], work: [i32; 4]) -> [i32; 4] {
    let width = (outer[2] - outer[0]).clamp(0, work[2] - work[0]);
    let height = (outer[3] - outer[1]).clamp(0, work[3] - work[1]);
    let left = outer[0].clamp(work[0], work[2] - width);
    let top = outer[1].clamp(work[1], work[3] - height);
    [left, top, left + width, top + height]
}

pub(crate) fn workspace_work_area(work: [i32; 4], monitor: [i32; 4]) -> [i32; 4] {
    [monitor[0], monitor[1], monitor[0] + work[2] - work[0], monitor[1] + work[3] - work[1]]
}

pub(crate) fn apply_dpi_scale_to_tree_update(
    update: &mut TreeUpdate,
    known_root: Option<NodeId>,
    scale: f64,
) -> Option<NodeId> {
    let root_id = update.tree.as_ref().map(|t| t.root).or(known_root);
    let safe_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    if let Some(root) = root_id {
        for (id, node) in &mut update.nodes {
            if *id == root {
                node.set_transform(Affine::scale(safe_scale));
            }
        }
    }
    root_id
}

pub(crate) const ZOOM_IN_CUR: &[u8] =
    include_bytes!("../cursors/zoom-in.cur");
pub(crate) const ZOOM_OUT_CUR: &[u8] =
    include_bytes!("../cursors/zoom-out.cur");

pub(crate) struct ParsedCursorResource {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) fn extract_cur_resource(data: &[u8], target_px: u32) -> Option<ParsedCursorResource> {
    if data.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([data[0], data[1]]);
    let kind = u16::from_le_bytes([data[2], data[3]]);
    let count = u16::from_le_bytes([data[4], data[5]]) as usize;
    if reserved != 0 || kind != 2 || count == 0 || data.len() < 6 + count * 16 {
        return None;
    }
    let target = target_px.max(1) as i32;
    let mut best: Option<(i32, i32, i32, u16, u16, usize, usize)> = None;
    for idx in 0..count {
        let base = 6 + idx * 16;
        let width = if data[base] == 0 { 256 } else { i32::from(data[base]) };
        let height = if data[base + 1] == 0 { 256 } else { i32::from(data[base + 1]) };
        let hotspot_x = u16::from_le_bytes([data[base + 4], data[base + 5]]);
        let hotspot_y = u16::from_le_bytes([data[base + 6], data[base + 7]]);
        let size = u32::from_le_bytes([
            data[base + 8],
            data[base + 9],
            data[base + 10],
            data[base + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            data[base + 12],
            data[base + 13],
            data[base + 14],
            data[base + 15],
        ]) as usize;
        let end = offset.checked_add(size)?;
        if size == 0 || end > data.len() {
            continue;
        }
        let diff = (width - target).abs();
        if best.is_none_or(|(best_diff, ..)| diff < best_diff) {
            best = Some((diff, width, height, hotspot_x, hotspot_y, offset, end));
        }
    }
    let (_, width, height, hotspot_x, hotspot_y, offset, end) = best?;
    let mut bytes = Vec::with_capacity(4 + (end - offset));
    bytes.extend_from_slice(&hotspot_x.to_le_bytes());
    bytes.extend_from_slice(&hotspot_y.to_le_bytes());
    bytes.extend_from_slice(&data[offset..end]);
    Some(ParsedCursorResource {
        width,
        height,
        bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{Node, Role, TreeId, TreeInfo};

    #[test]
    fn window_content_follows_the_corners_dwm_draws_at_every_scale() {
        let layout = |dpi: u32, dwm_rounds: bool, maximized: bool, arranged: bool| ctk_runtime::state::ShellLayout {
            scale: f64::from(dpi) / 96.0,
            maximized,
            tiled: arranged_edges(arranged),
            conventions: dwm_window_conventions(dwm_rounds),
            ..Default::default()
        };
        for (dpi, dwm_radius_px) in [(96, 8.0), (144, 12.0), (192, 16.0)] {
            let floating = layout(dpi, true, false, false);
            assert_eq!(floating.outer_corner_radius() * floating.scale as f32, dwm_radius_px, "{dpi} dpi");
            assert_eq!(floating.window_chrome().outer_corner_radius, floating.outer_corner_radius());
            assert_eq!(floating.window_chrome().control_shape, WindowControlShape::Caption, "{dpi} dpi");
            for square in [layout(dpi, true, true, false), layout(dpi, true, false, true), layout(dpi, false, false, false)] {
                assert_eq!(square.outer_corner_radius(), 0.0, "{dpi} dpi, maximized, snapped or unrounded");
            }
        }
    }

    #[test]
    fn default_windows_take_a_centred_share_of_the_work_area_with_the_whole_frame_inside() {
        let (surface, small) = ([0, 0, 2880, 1824], [0, 0, 1366, 728]);
        for (work, half_scale, expected) in [
            (surface, 2, [712, 428, 2168, 1396]), (surface, 3, [348, 186, 2532, 1638]), (surface, 4, [272, 174, 2608, 1649]),
            (small, 2, [129, 69, 1237, 659]), (small, 3, [125, 67, 1241, 661]), (small, 4, [121, 65, 1245, 663]),
        ] {
            let insets = FramelessInsets { side: 4 * half_scale, bottom: 4 * half_scale };
            let client = [1440, 960].map(|logical| logical * half_scale / 2);
            let outer = insets.default_outer(client, work);
            assert_eq!(outer, expected, "{work:?} at {}x", f64::from(half_scale) / 2.);
            assert_eq!(fit_to_work_area(outer, work), outer);
        }
        let monitor = [1920, 0, 3360, 900];
        assert!(fills_monitor([1440, 900], monitor) && fills_monitor([2000, 1000], monitor));
        assert!(!fills_monitor([1440, 899], monitor) && !fills_monitor([1200, 900], monitor));
    }

    #[test]
    fn stale_normal_rects_shrink_and_move_onto_the_current_work_area() {
        let (surface, small) = ([0, 0, 2880, 1824], [0, 0, 1366, 728]);
        let from_larger_monitor = [3200, 300, 6200, 2200];
        assert_eq!(fit_to_work_area(from_larger_monitor, small), small);
        assert_eq!(fit_to_work_area([-16, 0, 2896, 1936], surface), surface);
        assert_eq!(fit_to_work_area([-500, 600, 700, 1300], surface), [0, 600, 1200, 1300]);
        assert_eq!(fit_to_work_area([2000, 1500, 3200, 2300], surface), [1680, 1024, 2880, 1824]);
        let top_taskbar = workspace_work_area([1920, 48, 3840, 1080], [1920, 0, 3840, 1080]);
        assert_eq!(top_taskbar, [1920, 0, 3840, 1032]);
        assert_eq!(fit_to_work_area([1900, -10, 4000, 1200], top_taskbar), top_taskbar);
    }

    #[test]
    fn a_contact_move_keeps_the_grab_point_under_the_finger_and_restores_proportionally() {
        let insets = FramelessInsets { side: 16, bottom: 16 };
        let mut drag = ContactMove::new(7);
        assert_eq!(drag.window_origin([500, 30]), None);
        drag.grab_at([500, 30], [300, 10]);
        assert_eq!(drag.window_origin([620, 410]), Some([420, 390]));
        assert_eq!(insets.restored_origin_under_pointer([1440, 30], [1440, 30], 2880, 1232), [1440 - 600 - 16, 0]);
        assert_eq!(insets.restored_origin_under_pointer([2000, 70], [720, 40], 2880, 1232), [2000 - 300 - 16, 30]);
    }

    #[test]
    fn win4_a_launch_waits_for_a_starting_instance_and_takes_over_from_one_that_closed() {
        let run = |owner_free_after: Option<usize>, window_after: Option<usize>| {
            let (clock, attempts, mut waits) = (std::cell::Cell::new(0u64), std::cell::Cell::new(0usize), Vec::new());
            let outcome = hand_off(
                || clock.get(),
                |wait| {
                    waits.push(wait);
                    clock.set(clock.get() + u64::from(wait));
                    owner_free_after.is_some_and(|after| attempts.get() >= after)
                },
                || {
                    attempts.set(attempts.get() + 1);
                    window_after.is_some_and(|after| attempts.get() > after)
                },
            );
            (outcome, attempts.get(), waits.len(), waits.first().copied(), waits.get(1).copied())
        };
        assert_eq!(run(Some(0), None), (HandOff::Primary, 0, 1, Some(0), None));
        assert_eq!(run(None, Some(3)), (HandOff::Forwarded, 4, 4, Some(0), Some(HAND_OFF_RETRY_MS)));
        assert_eq!(run(Some(2), None), (HandOff::Primary, 2, 3, Some(0), Some(HAND_OFF_RETRY_MS)));
        let unanswered = run(None, None);
        assert_eq!((unanswered.0, unanswered.2), (HandOff::Unanswered, (HAND_OFF_LIMIT_MS / u64::from(HAND_OFF_RETRY_MS)) as usize + 1));
    }

    #[test]
    fn encodes_and_decodes_open_paths_roundtrip() {
        let paths = vec![
            r"C:\Users\hogba\photo.jpg".to_string(),
            r"C:\Users\hogba\with spaces\heavy.drawing".to_string(),
        ];
        let payload = encode_open_paths_payload(&paths);
        let decoded = decode_open_paths_payload(&payload);
        assert_eq!(decoded, paths.iter().map(PathBuf::from).collect::<Vec<_>>());
    }

    #[test]
    fn pen_and_popup_math_stay_within_bounds() {
        assert!((normalize_pen_pressure(512, true) - 0.5).abs() < 1e-6);
        assert!((normalize_pen_pressure(2048, true) - 1.0).abs() < 1e-6);
        assert!((normalize_pen_pressure(0, false) - 1.0).abs() < 1e-6);
        assert!((tilt_deg_to_rad(45) - std::f32::consts::FRAC_PI_4).abs() < 1e-5);
        assert!((rotation_deg_to_rad(180) - std::f32::consts::PI).abs() < 1e-5);

        let below = place_popup_logical([100.0, 40.0, 80.0, 28.0], [200, 150], [1600, 1000]);
        assert_eq!(below, [100.0, 68.0, 200.0, 150.0]);
        let flipped = place_popup_logical([1500.0, 920.0, 80.0, 28.0], [200, 150], [1600, 1000]);
        assert_eq!(flipped, [1400.0, 770.0, 200.0, 150.0]);
    }

    #[test]
    fn dpi_scale_applies_affine_to_root_node() {
        let root = NodeId(1);
        let mut update = TreeUpdate {
            nodes: vec![(root, Node::new(Role::Window))],
            tree: Some(TreeInfo::new(root)),
            tree_id: TreeId::ROOT,
            focus: root,
        };
        let resolved = apply_dpi_scale_to_tree_update(&mut update, None, 2.0);
        assert_eq!(resolved, Some(root));
        assert_eq!(update.nodes[0].1.transform(), Some(&Affine::scale(2.0)));

        let mut focus_only = TreeUpdate {
            nodes: Vec::new(),
            tree: None,
            tree_id: TreeId::ROOT,
            focus: NodeId(8),
        };
        let resolved_focus = apply_dpi_scale_to_tree_update(&mut focus_only, Some(root), 2.0);
        assert_eq!(resolved_focus, Some(root));
        assert_eq!(focus_only.focus, NodeId(8));
        assert!(focus_only.nodes.is_empty());
    }

    #[test]
    fn extracts_embedded_zoom_cursors_for_each_dpi_size() {
        for (target, expected_size, expected_hot) in [
            (32, 32, 11u16),
            (48, 48, 16u16),
            (64, 64, 22u16),
            (96, 96, 33u16),
        ] {
            let zoom_in = extract_cur_resource(ZOOM_IN_CUR, target).expect("zoom-in");
            let zoom_out = extract_cur_resource(ZOOM_OUT_CUR, target).expect("zoom-out");
            assert_eq!((zoom_in.width, zoom_in.height), (expected_size, expected_size));
            assert_eq!((zoom_out.width, zoom_out.height), (expected_size, expected_size));
            assert_eq!(u16::from_le_bytes([zoom_in.bytes[0], zoom_in.bytes[1]]), expected_hot);
            assert_eq!(u16::from_le_bytes([zoom_in.bytes[2], zoom_in.bytes[3]]), expected_hot);
            assert_ne!(zoom_in.bytes, zoom_out.bytes);
        }
        assert!(extract_cur_resource(&[], 32).is_none());
    }

    #[test]
    fn tooltip_visual_clips_every_open_render_and_ignores_closed_ones() {
        let mut visual = TooltipVisualState::default();
        assert_eq!(visual.render_clip(120.0, 36.0), None);
        assert_eq!(visual.place([120.0, 36.0], true), [120.0, 36.0]);
        assert_eq!(visual.render_clip(120.0, 36.0), Some([120.0, 36.0]));
        assert_eq!(visual.render_clip(120.0, 36.0), Some([120.0, 36.0]));
        assert_eq!(visual.render_clip(140.0, 40.0), Some([140.0, 40.0]));
        assert_eq!(visual.place([0.0, 0.0], false), [0.0, 0.0]);
        assert_eq!(visual.render_clip(120.0, 36.0), None);
        assert_eq!(visual.render_clip(140.0, 40.0), None);
        assert_eq!(visual.place([120.0, 36.0], true), [120.0, 36.0]);
        assert_eq!(visual.render_clip(120.0, 36.0), Some([120.0, 36.0]));
    }
}
