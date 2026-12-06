use accesskit::{Affine, NodeId, TreeUpdate};
use ctk::{PlacementRequest, place_anchored};
use ctk_scene::{Rect, Size};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SingleInstance {
    pub window_class: String,
    pub open_paths_tag: usize,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FramelessInsets {
    pub side: i32,
    pub bottom: i32,
}

impl FramelessInsets {
    pub(crate) fn outer_for_client(self, [left, top, right, bottom]: [i32; 4]) -> [i32; 4] {
        [left - self.side, top, right + self.side, bottom + self.bottom]
    }

    pub(crate) fn fit_to_work_area(self, outer: [i32; 4], work: [i32; 4]) -> [i32; 4] {
        let client = [outer[0] + self.side, outer[1], outer[2] - self.side, outer[3] - self.bottom];
        let width = (client[2] - client[0]).clamp(0, work[2] - work[0]);
        let height = (client[3] - client[1]).clamp(0, work[3] - work[1]);
        let left = client[0].clamp(work[0], work[2] - width);
        let top = client[1].clamp(work[1], work[3] - height);
        self.outer_for_client([left, top, left + width, top + height])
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
    include_bytes!("../../../apps/layer-windows/cursors/zoom-in.cur");
pub(crate) const ZOOM_OUT_CUR: &[u8] =
    include_bytes!("../../../apps/layer-windows/cursors/zoom-out.cur");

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
    fn restored_and_initial_frameless_windows_keep_their_client_inside_the_work_area() {
        let insets = FramelessInsets { side: 16, bottom: 16 };
        let surface_pro = [0, 0, 2880, 1824];
        let oversized = insets.outer_for_client([258, 245, 258 + 2880, 245 + 1920]);
        assert_eq!(insets.fit_to_work_area(oversized, surface_pro), [-16, 0, 2896, 1840]);
        let offscreen = insets.outer_for_client([2000, 1500, 3200, 2300]);
        assert_eq!(insets.fit_to_work_area(offscreen, surface_pro), insets.outer_for_client([1680, 1024, 2880, 1824]));
        let inside = insets.outer_for_client([100, 80, 1300, 880]);
        assert_eq!(insets.fit_to_work_area(inside, surface_pro), inside);
        let top_taskbar = workspace_work_area([1920, 48, 3840, 1080], [1920, 0, 3840, 1080]);
        assert_eq!(top_taskbar, [1920, 0, 3840, 1032]);
        assert_eq!(insets.fit_to_work_area(insets.outer_for_client([1900, -10, 4000, 1200]), top_taskbar),
            insets.outer_for_client([1920, 0, 3840, 1032]));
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
}
