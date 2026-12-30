use ctk_scene::{ClipId, CornerCurve, DrawCmd, Radii, Rect, SceneTransaction, ShapeKind};

fn painted_rounded_contains(rect: Rect, shape: ShapeKind, radii: Radii, pt: [f32; 2], curve: CornerCurve) -> bool {
    if !rect.contains(pt) {
        return false;
    }
    match shape {
        ShapeKind::Circle => {
            if radii == Radii::ZERO {
                ctk_scene::rect_contains_shape(rect, ShapeKind::Circle, radii, pt, CornerCurve::CIRCLE)
            } else {
                ctk_scene::rect_contains_shape(rect, ShapeKind::Squircle, radii, pt, CornerCurve::CIRCLE)
            }
        }
        other => ctk_scene::rect_contains_shape(rect, other, radii, pt, curve),
    }
}

fn clip_chain_contains(scene: &SceneTransaction, mut clip: Option<ClipId>, pt: [f32; 2], curve: CornerCurve) -> bool {
    while let Some(cid) = clip {
        let Some(node) = scene.clips.get(cid) else { break };
        let off = scene.transforms.world_offset(node.transform);
        let sc = scene.transforms.world_scale(node.transform);
        if sc[0].abs() < f32::EPSILON || sc[1].abs() < f32::EPSILON {
            return false;
        }
        let local = [(pt[0] - off[0]) / sc[0], (pt[1] - off[1]) / sc[1]];
        if !painted_rounded_contains(node.rect, node.shape, node.radii, local, curve) {
            return false;
        }
        clip = node.parent;
    }
    true
}

pub fn extract_painted_shells(scene: &SceneTransaction, start_index: usize) -> Vec<(usize, Rect)> {
    let mut out = Vec::new();
    for (idx, cmd) in scene.display_list.commands.iter().enumerate().skip(start_index) {
        let (rect, transform, effect) = match cmd {
            DrawCmd::GlassPanel { rect, transform, effect, .. }
            | DrawCmd::GlassPath { rect, transform, effect, .. } => (*rect, *transform, *effect),
            _ => continue,
        };
        if rect.is_empty() || scene.effects.effective_opacity(effect) <= 0.001 {
            continue;
        }
        let wb = scene.transforms.transform_rect(transform, rect);
        if wb.width < 1.0 || wb.height < 1.0 {
            continue;
        }
        out.push((idx, wb));
    }
    out
}

pub fn shell_cmd_contains(scene: &SceneTransaction, cmd_index: usize, pt: [f32; 2], curve: CornerCurve) -> bool {
    let Some(cmd) = scene.display_list.commands.get(cmd_index) else { return false };
    match cmd {
        DrawCmd::GlassPanel { rect, radii, shape, transform, clip, effect, .. } => {
            if scene.effects.effective_opacity(*effect) <= 0.001 || !clip_chain_contains(scene, *clip, pt, curve) {
                return false;
            }
            let off = scene.transforms.world_offset(*transform);
            let sc = scene.transforms.world_scale(*transform);
            if sc[0].abs() < f32::EPSILON || sc[1].abs() < f32::EPSILON {
                return false;
            }
            let local = [(pt[0] - off[0]) / sc[0], (pt[1] - off[1]) / sc[1]];
            painted_rounded_contains(*rect, *shape, *radii, local, curve)
        }
        DrawCmd::GlassPath { rect, origin, path, transform, clip, effect, .. } => {
            if scene.effects.effective_opacity(*effect) <= 0.001 || !clip_chain_contains(scene, *clip, pt, curve) {
                return false;
            }
            let off = scene.transforms.world_offset(*transform);
            let sc = scene.transforms.world_scale(*transform);
            if sc[0].abs() < f32::EPSILON || sc[1].abs() < f32::EPSILON {
                return false;
            }
            let local = [(pt[0] - off[0]) / sc[0], (pt[1] - off[1]) / sc[1]];
            rect.contains(local) && path.contains([local[0] - origin[0], local[1] - origin[1]])
        }
        _ => false,
    }
}

pub fn baseline_shell_rects(scene: &SceneTransaction) -> Vec<[i32; 4]> {
    extract_painted_shells(scene, 0)
        .into_iter()
        .map(|(_, r)| [r.x.round() as i32, r.y.round() as i32, r.width.round() as i32, r.height.round() as i32])
        .collect()
}

pub fn new_surface_shells(scene: &SceneTransaction, baseline: &[[i32; 4]]) -> Vec<(usize, Rect)> {
    let mut remaining = baseline.to_vec();
    let mut out = Vec::new();
    for (idx, r) in extract_painted_shells(scene, 0) {
        let key = [r.x.round() as i32, r.y.round() as i32, r.width.round() as i32, r.height.round() as i32];
        if let Some(pos) = remaining.iter().position(|b| *b == key) {
            remaining.remove(pos);
            continue;
        }
        out.push((idx, r));
    }
    out
}
