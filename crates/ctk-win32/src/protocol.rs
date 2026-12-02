use accesskit::{Affine, NodeId, TreeUpdate};
use ctk::{PlacementRequest, place_anchored};
use ctk_scene::{Rect, Size};
use std::path::PathBuf;

pub(crate) const COPYDATA_OPEN_PATHS_TAG: usize = 0x4341_5059;

pub(crate) fn instance_window_class(instance_key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in instance_key.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("CapyCanvasGpu_{hash:016x}")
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

#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{Node, Role, TreeId, TreeInfo};

    #[test]
    fn encodes_and_decodes_open_paths_roundtrip() {
        let paths = vec![
            r"C:\Users\hogba\photo.jpg".to_string(),
            r"C:\Users\hogba\with spaces\heavy.capy".to_string(),
        ];
        let payload = encode_open_paths_payload(&paths);
        let decoded = decode_open_paths_payload(&payload);
        assert_eq!(decoded, paths.iter().map(PathBuf::from).collect::<Vec<_>>());
    }

    #[test]
    fn instance_window_class_is_stable_and_isolated_per_storage_dir() {
        let a = instance_window_class(r"C:\temp\run-1");
        let b = instance_window_class(r"C:\temp\run-2");
        assert_eq!(a, instance_window_class(r"C:\temp\run-1"));
        assert_ne!(a, b);
        assert!(a.starts_with("CapyCanvasGpu_"));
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
}
