use layer_color::photo::{DeliveryMetadata, ExportMetadata, MetadataKeep};
use layer_core::authored::vector::{Cap, FillRule, Join, PaintEntry, PathGeometry, PathItem, Stroke, VectorObject};
use layer_core::authored::{OccurrenceContent, OccurrenceHandle, SceneIndex, SceneScope, SceneSnapshot, SceneView};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::{BlendSpace, EffectKind, ImageResolution, LayerBlend, ResolutionUnit};
use layer_render_wgpu::snapshot::SnapshotRenderer;
use layer_ui::{ExportBackground, ExportRecipe, ExportResolution};
use std::fmt::Write as _;
use std::io::Write;
use std::sync::Arc;

pub(crate) fn embedded_png_recipe() -> ExportRecipe {
    ExportRecipe {
        resolution: ExportResolution::Omit,
        metadata: ExportMetadata { keep: MetadataKeep::None, remove_location: true },
        ..ExportRecipe::web_share()
    }
}

pub(crate) fn embedded_png_metadata() -> DeliveryMetadata {
    DeliveryMetadata {
        resolution: None,
        photo: Default::default(),
        policy: embedded_png_recipe().metadata,
    }
}

const STROKE_OUTLINE_TOLERANCE: f64 = 0.25;

fn fmt_num(v: f64) -> String {
    let v = if v.abs() < 1e-4 { 0. } else { v };
    let rounded = (v * 1000.).round() / 1000.;
    let mut s = format!("{rounded:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s
    }
}

fn fmt_opacity(v: f64) -> String {
    let clamped = v.clamp(0., 1.);
    let rounded = (clamped * 10_000.).round() / 10_000.;
    let mut s = format!("{rounded:.4}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s.is_empty() { "0".into() } else { s }
}

fn srgb_hex_alpha(color: RgbColor) -> Option<(String, f64)> {
    let [r, g, b, a] = color.encoded_in(RgbSpace::Srgb).ok()?;
    let byte = |c: f32| (c.clamp(0., 1.) * 255.).round() as u8;
    Some((format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b)), f64::from(a.clamp(0., 1.))))
}

fn css_blend_mode(blend: LayerBlend, space: BlendSpace) -> Option<&'static str> {
    match blend {
        LayerBlend::Darken => Some("darken"),
        LayerBlend::Lighten => Some("lighten"),
        _ if space == BlendSpace::Linear => None,
        LayerBlend::Multiply => Some("multiply"),
        LayerBlend::Screen => Some("screen"),
        LayerBlend::Overlay => Some("overlay"),
        LayerBlend::ColorDodge => Some("color-dodge"),
        LayerBlend::ColorBurn => Some("color-burn"),
        LayerBlend::HardLight => Some("hard-light"),
        LayerBlend::Difference => Some("difference"),
        LayerBlend::Exclusion => Some("exclusion"),
        LayerBlend::Hue => Some("hue"),
        LayerBlend::Saturation => Some("saturation"),
        LayerBlend::Color => Some("color"),
        LayerBlend::Luminosity => Some("luminosity"),
        _ => None,
    }
}

fn cap_attr(cap: Cap) -> &'static str {
    match cap {
        Cap::Butt => "butt",
        Cap::Round => "round",
        Cap::Square => "square",
    }
}

fn join_attr(join: Join) -> &'static str {
    match join {
        Join::Miter => "miter",
        Join::Round => "round",
        Join::Bevel => "bevel",
    }
}

fn fill_rule_attr(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "nonzero",
        FillRule::EvenOdd => "evenodd",
    }
}

fn geometry_path_d(geometry: &PathGeometry) -> String {
    let mut d = String::new();
    for subpath in geometry.subpaths() {
        if subpath.is_empty() {
            continue;
        }
        if !d.is_empty() {
            d.push(' ');
        }
        let first = subpath.anchor(0).point();
        let _ = write!(d, "M {} {}", fmt_num(first[0]), fmt_num(first[1]));
        let seg_count = subpath.segment_count();
        if seg_count == 0 {
            let _ = write!(d, " L {} {}", fmt_num(first[0]), fmt_num(first[1]));
            continue;
        }
        for i in 0..seg_count {
            let seg = subpath.segment(i);
            let closing = subpath.closed && i + 1 == seg_count;
            if seg.is_line() {
                if !closing {
                    let _ = write!(d, " L {} {}", fmt_num(seg.to[0]), fmt_num(seg.to[1]));
                }
            } else {
                let _ = write!(
                    d,
                    " C {} {} {} {} {} {}",
                    fmt_num(seg.control[0][0]),
                    fmt_num(seg.control[0][1]),
                    fmt_num(seg.control[1][0]),
                    fmt_num(seg.control[1][1]),
                    fmt_num(seg.to[0]),
                    fmt_num(seg.to[1]),
                );
            }
        }
        if subpath.closed {
            d.push_str(" Z");
        }
    }
    d
}

fn rings_path_d(rings: &[Vec<[f64; 2]>]) -> String {
    let mut d = String::new();
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        if !d.is_empty() {
            d.push(' ');
        }
        let _ = write!(d, "M {} {}", fmt_num(ring[0][0]), fmt_num(ring[0][1]));
        for p in &ring[1..] {
            let _ = write!(d, " L {} {}", fmt_num(p[0]), fmt_num(p[1]));
        }
        d.push_str(" Z");
    }
    d
}

fn write_stroke_attrs(out: &mut String, stroke: &Stroke, hex: &str, alpha: f64) {
    let _ = write!(out, " stroke=\"{hex}\"");
    if alpha < 0.9999 {
        let _ = write!(out, " stroke-opacity=\"{}\"", fmt_opacity(alpha));
    }
    let _ = write!(
        out,
        " stroke-width=\"{}\" stroke-linecap=\"{}\" stroke-linejoin=\"{}\"",
        fmt_num(stroke.width),
        cap_attr(stroke.cap),
        join_attr(stroke.join),
    );
    if stroke.join == Join::Miter && (stroke.miter_limit - 4.).abs() > 1e-4 {
        let _ = write!(out, " stroke-miterlimit=\"{}\"", fmt_num(stroke.miter_limit));
    }
}

fn emit_path_item(out: &mut String, item: &PathItem) {
    if item.hidden {
        return;
    }
    let d = geometry_path_d(&item.geometry);
    if d.is_empty() {
        return;
    }
    if let [PaintEntry::Fill(fill), PaintEntry::Stroke(stroke)] = item.style.entries.as_ref()
        && stroke.profile.is_none()
        && stroke.width > 0.
        && let (Some((f_hex, f_alpha)), Some((s_hex, s_alpha))) = (
            fill.paint.rgb().and_then(srgb_hex_alpha),
            stroke.paint.rgb().and_then(srgb_hex_alpha),
        )
    {
        let _ = write!(out, "<path d=\"{d}\" fill=\"{f_hex}\"");
        if f_alpha < 0.9999 {
            let _ = write!(out, " fill-opacity=\"{}\"", fmt_opacity(f_alpha));
        }
        let _ = write!(out, " fill-rule=\"{}\"", fill_rule_attr(item.fill_rule));
        write_stroke_attrs(out, stroke, &s_hex, s_alpha);
        out.push_str("/>\n");
        return;
    }
    for entry in item.style.entries.iter() {
        match entry {
            PaintEntry::Fill(fill) => {
                let Some((hex, alpha)) = fill.paint.rgb().and_then(srgb_hex_alpha) else { continue };
                if alpha <= 0. {
                    continue;
                }
                let _ = write!(out, "<path d=\"{d}\" fill=\"{hex}\"");
                if alpha < 0.9999 {
                    let _ = write!(out, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                }
                let _ = writeln!(out, " fill-rule=\"{}\" stroke=\"none\"/>", fill_rule_attr(item.fill_rule));
            }
            PaintEntry::Stroke(stroke) if stroke.width > 0. => {
                let Some((hex, alpha)) = stroke.paint.rgb().and_then(srgb_hex_alpha) else { continue };
                if alpha <= 0. {
                    continue;
                }
                if stroke.profile.is_some() {
                    let rings = item.stroke_outline(stroke, STROKE_OUTLINE_TOLERANCE);
                    let outline_d = rings_path_d(&rings);
                    if outline_d.is_empty() {
                        continue;
                    }
                    let _ = write!(out, "<path d=\"{outline_d}\" fill=\"{hex}\"");
                    if alpha < 0.9999 {
                        let _ = write!(out, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                    }
                    out.push_str(" fill-rule=\"nonzero\" stroke=\"none\"/>\n");
                } else {
                    let _ = write!(out, "<path d=\"{d}\" fill=\"none\"");
                    write_stroke_attrs(out, stroke, &hex, alpha);
                    out.push_str("/>\n");
                }
            }
            _ => {}
        }
    }
}

fn emit_vector_layer(out: &mut String, vector: &VectorObject, offset: [f64; 2], opacity: f32, blend: Option<&str>) {
    out.push_str("<g");
    if offset[0].abs() > 1e-4 || offset[1].abs() > 1e-4 {
        let _ = write!(out, " transform=\"translate({},{})\"", fmt_num(offset[0]), fmt_num(offset[1]));
    }
    if opacity < 0.9999 {
        let _ = write!(out, " opacity=\"{}\"", fmt_opacity(f64::from(opacity)));
    }
    if let Some(mode) = blend {
        let _ = write!(out, " style=\"mix-blend-mode:{mode}\"");
    }
    out.push_str(">\n");
    for (_, item) in vector.paths().rev() {
        emit_path_item(out, item);
    }
    out.push_str("</g>\n");
}

fn collect_subtree_members(scene: SceneView<'_>, root: OccurrenceHandle, out: &mut Vec<OccurrenceHandle>) {
    if !out.contains(&root) {
        out.push(root);
    }
    for &desc in &scene.descendants(root) {
        if !out.contains(&desc) {
            out.push(desc);
        }
        for att in scene.attached(desc) {
            if !out.contains(&att) {
                collect_subtree_members(scene, att, out);
            }
        }
    }
    for att in scene.attached(root) {
        if !out.contains(&att) {
            collect_subtree_members(scene, att, out);
        }
    }
}

fn emit_raster_image(
    out: &mut String,
    renderer: &SnapshotRenderer,
    members: Vec<OccurrenceHandle>,
    neutralize: Option<OccurrenceHandle>,
    extents: [[u32; 2]; 2],
    opacity: f32,
    blend: Option<&str>,
) -> Result<(), String> {
    let [doc_extent, out_extent] = extents;
    let base = renderer.scene();
    let scoped_scene = if let Some(target) = neutralize {
        let mut artwork = base.artwork.clone();
        if let Some(occ) = artwork.occurrences.get_mut(target) {
            occ.opacity = 1.0;
            occ.blend = LayerBlend::Normal;
        }
        let index = Arc::new(SceneIndex::build(&artwork)?);
        let mut snap = SceneSnapshot::new(artwork, index, base.owner, base.revision, base.context.clone());
        snap.memory = base.memory.clone();
        Arc::new(snap)
    } else {
        base.clone()
    };
    let mut scoped = renderer
        .gpu()
        .capture_scene(scoped_scene, SceneScope::Members(members.into()), renderer.control())
        .map_err(|e| e.to_string())?;
    scoped.set_output_extent(out_extent)?;
    scoped.set_output_metadata(embedded_png_metadata())?;
    scoped.set_shade_paper(true);
    let embed = embedded_png_recipe();
    let mut png = Vec::new();
    if !scoped.output().write_visible_png(&mut png, &embed.interpretation(), embed.encoding, embed.background.matte())? {
        return Ok(());
    }
    let encoded = crate::base64::encode(&png);
    let _ = write!(out, "<image x=\"0\" y=\"0\" width=\"{}\" height=\"{}\"", doc_extent[0], doc_extent[1]);
    if opacity < 0.9999 {
        let _ = write!(out, " opacity=\"{}\"", fmt_opacity(f64::from(opacity)));
    }
    if let Some(mode) = blend {
        let _ = write!(out, " style=\"mix-blend-mode:{mode}\"");
    }
    let _ = writeln!(out, " href=\"data:image/png;base64,{encoded}\"/>");
    Ok(())
}

fn has_visible_modifiers(scene: SceneView<'_>, h: OccurrenceHandle) -> bool {
    scene.mask(h).is_some_and(|(m, _)| m.enabled)
        || scene.attached_effects(h).iter().any(|&e| scene.occurrence(e).is_some_and(|o| o.visible))
        || scene.clipped(h).iter().any(|&c| scene.occurrence(c).is_some_and(|o| o.visible))
}

fn reads_backdrop(scene: SceneView<'_>, h: OccurrenceHandle) -> bool {
    let Some(occ) = scene.occurrence(h) else { return false };
    if !occ.visible || matches!(occ.content, OccurrenceContent::Selection(_)) {
        return false;
    }
    if scene.attachment_target(h).is_none()
        && scene.effect(h).is_some_and(|e| e.program.kind == EffectKind::Adjustment)
    {
        return true;
    }
    match occ.blend {
        LayerBlend::Normal => false,
        LayerBlend::PassThrough if matches!(occ.content, OccurrenceContent::Stack(_)) => {
            scene.children(Some(h)).iter().any(|&child| {
                scene.attachment_target(child).is_none() && reads_backdrop(scene, child)
            })
        }
        _ => true,
    }
}

fn needs_backdrop(scene: SceneView<'_>, h: OccurrenceHandle) -> bool {
    let Some(occ) = scene.occurrence(h) else { return false };
    if !occ.visible {
        return false;
    }
    let standalone_adjustment = scene.attachment_target(h).is_none()
        && scene.effect(h).is_some_and(|e| e.program.kind == EffectKind::Adjustment);
    if standalone_adjustment {
        return true;
    }
    if !matches!(occ.blend, LayerBlend::Normal | LayerBlend::PassThrough)
        && css_blend_mode(occ.blend, scene.composition().blend).is_none()
    {
        return true;
    }
    if matches!(occ.content, OccurrenceContent::Stack(_)) && occ.blend == LayerBlend::PassThrough {
        if occ.opacity < 0.9999 || has_visible_modifiers(scene, h) {
            return reads_backdrop(scene, h);
        }
        return scene.children(Some(h)).iter().any(|&child| {
            scene.attachment_target(child).is_none()
                && !matches!(scene.occurrence(child).map(|o| &o.content), Some(OccurrenceContent::Selection(_)))
                && needs_backdrop(scene, child)
        });
    }
    false
}

fn emit_stack(
    out: &mut String,
    renderer: &SnapshotRenderer,
    scene: SceneView<'_>,
    parent: Option<OccurrenceHandle>,
    doc_extent: [u32; 2],
    out_extent: [u32; 2],
) -> Result<(), String> {
    let entries: Vec<OccurrenceHandle> = scene
        .children(parent)
        .iter()
        .rev()
        .copied()
        .filter(|&h| {
            scene.attachment_target(h).is_none()
                && scene.occurrence(h).is_some_and(|o| o.visible && !matches!(o.content, OccurrenceContent::Selection(_)))
        })
        .collect();

    let start = if let Some(last) = entries.iter().rposition(|&h| needs_backdrop(scene, h)) {
        let mut members = Vec::new();
        for &h in &entries[..=last] {
            collect_subtree_members(scene, h, &mut members);
        }
        emit_raster_image(out, renderer, members, None, [doc_extent, out_extent], 1.0, None)?;
        last + 1
    } else {
        0
    };

    for &h in &entries[start..] {
        let Some(occ) = scene.occurrence(h) else { continue };
        let modifiers = has_visible_modifiers(scene, h);
        let css_blend = css_blend_mode(occ.blend, scene.composition().blend);
        match occ.content {
            OccurrenceContent::Paint(ph)
                if !modifiers
                    && scene.artwork().paint.get(ph).is_some_and(|p| p.base.is_none() && p.operations.is_empty() && p.raster.is_empty()) => {}
            OccurrenceContent::Vector(vh) if !modifiers => {
                if let Some(vector) = scene.artwork().vectors.get(vh) {
                    emit_vector_layer(out, vector, scene.occurrence_offset64(h), occ.opacity, css_blend);
                }
            }
            OccurrenceContent::Stack(_) if !modifiers => {
                let mut inner = String::new();
                emit_stack(&mut inner, renderer, scene, Some(h), doc_extent, out_extent)?;
                if !inner.is_empty() {
                    let mut styles = Vec::new();
                    if let Some(mode) = css_blend {
                        styles.push(format!("mix-blend-mode:{mode}"));
                    }
                    if occ.blend != LayerBlend::PassThrough {
                        styles.push("isolation:isolate".into());
                    }
                    out.push_str("<g");
                    if occ.opacity < 0.9999 {
                        let _ = write!(out, " opacity=\"{}\"", fmt_opacity(f64::from(occ.opacity)));
                    }
                    if !styles.is_empty() {
                        let _ = write!(out, " style=\"{}\"", styles.join(";"));
                    }
                    out.push_str(">\n");
                    out.push_str(&inner);
                    out.push_str("</g>\n");
                }
            }
            OccurrenceContent::Effect(_)
                if !modifiers
                    && layer_core::paper::lit_paper(scene).is_none_or(|(paper, _)| paper != h)
                    && scene.effect(h).and_then(|e| e.constant_color()).is_some() =>
            {
                let color = scene.effect(h).and_then(|e| e.constant_color()).unwrap();
                if let Some((hex, alpha)) = srgb_hex_alpha(color) && alpha > 0. {
                    let _ = write!(out, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"{hex}\"", doc_extent[0], doc_extent[1]);
                    if alpha < 0.9999 {
                        let _ = write!(out, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                    }
                    if occ.opacity < 0.9999 {
                        let _ = write!(out, " opacity=\"{}\"", fmt_opacity(f64::from(occ.opacity)));
                    }
                    if let Some(mode) = css_blend {
                        let _ = write!(out, " style=\"mix-blend-mode:{mode}\"");
                    }
                    out.push_str("/>\n");
                }
            }
            OccurrenceContent::Selection(_) => {}
            _ => {
                let mut members = Vec::new();
                collect_subtree_members(scene, h, &mut members);
                emit_raster_image(out, renderer, members, Some(h), [doc_extent, out_extent], occ.opacity, css_blend)?;
            }
        }
    }
    Ok(())
}

fn svg_dimensions(out_extent: [u32; 2], resolution: Option<ImageResolution>) -> (String, String) {
    match resolution {
        Some(res) => {
            let (unit, scale) = match res.unit {
                ResolutionUnit::Inch => ("in", 1.),
                ResolutionUnit::Centimetre => ("cm", 1.),
                ResolutionUnit::Metre => ("mm", 1000.),
            };
            let dims = [0, 1].map(|axis| {
                let [num, den] = res.density[axis];
                let per_unit = f64::from(num) / f64::from(den);
                format!("{}{unit}", fmt_num(f64::from(out_extent[axis]) / per_unit * scale))
            });
            (dims[0].clone(), dims[1].clone())
        }
        None => (out_extent[0].to_string(), out_extent[1].to_string()),
    }
}

pub fn write_svg(
    renderer: &mut SnapshotRenderer,
    mut output: impl Write,
    recipe: &ExportRecipe,
) -> Result<layer_color::OutputStatistics, String> {
    let scene_snap = renderer.scene().clone();
    let scene = scene_snap.view();
    let doc_extent = scene.composition().size;
    let out_extent = renderer.output_extent();
    let resolution = renderer.output_resolution();
    let (width_attr, height_attr) = svg_dimensions(out_extent, resolution);

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width_attr}\" height=\"{height_attr}\" viewBox=\"0 0 {} {}\">",
        doc_extent[0], doc_extent[1]
    );
    match recipe.background {
        ExportBackground::White => {
            let _ = writeln!(svg, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>", doc_extent[0], doc_extent[1]);
        }
        ExportBackground::Black => {
            let _ = writeln!(svg, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#000000\"/>", doc_extent[0], doc_extent[1]);
        }
        ExportBackground::Preserve => {}
    }
    emit_stack(&mut svg, renderer, scene, None, doc_extent, out_extent)?;
    svg.push_str("</svg>\n");
    output.write_all(svg.as_bytes()).map_err(|e| e.to_string())?;
    Ok(layer_color::OutputStatistics::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NativeHost, Renderer, export::ExportTask};
    use layer_core::authored::vector::{
        Anchor, Cap, Fill, ItemId, Join, LiveShape, Paint, PaintEntry, PathGeometry, PathItem, Record,
        ShapeKind, Stroke, Style, Subpath, VectorObject, WidthKnot, WidthProfile,
    };
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::{BlendSpace, Document, DocumentNames, Editor, ImageResolution, LayerBlend};
    use layer_render_wgpu::WgpuRasterizer;
    use layer_ui::{CommandId, ExportDraftAction, ExportFormat, ExportRecipe, ExportResolution, LayerAction, UiAction, UiSession};
    use std::io::Cursor;

    fn group_has_image(group: &resvg::usvg::Group) -> bool {
        group.children().iter().any(|node| match node {
            resvg::usvg::Node::Image(_) => true,
            resvg::usvg::Node::Group(sub) => group_has_image(sub),
            _ => false,
        })
    }

    fn render_tree_group(
        group: &resvg::usvg::Group,
        root_tx: resvg::tiny_skia::Transform,
        parent_tx: resvg::tiny_skia::Transform,
        pixmap: &mut resvg::tiny_skia::PixmapMut,
    ) {
        use resvg::tiny_skia::{BlendMode, Pixmap, PixmapPaint, Transform};
        use resvg::usvg;

        for node in group.children() {
            match node {
                usvg::Node::Image(img) if img.is_visible() => {
                    if let usvg::ImageKind::PNG(data) = img.kind() {
                        let decoded = Pixmap::decode_png(data).expect("embedded PNG decodes");
                        let paint = PixmapPaint {
                            opacity: 1.0,
                            blend_mode: BlendMode::SourceOver,
                            quality: resvg::tiny_skia::FilterQuality::Bilinear,
                        };
                        let tx = root_tx.pre_concat(img.abs_transform());
                        pixmap.draw_pixmap(0, 0, decoded.as_ref(), &paint, tx, None);
                    }
                }
                usvg::Node::Group(sub) => {
                    if group_has_image(sub) {
                        let child_parent_tx = parent_tx.pre_concat(sub.transform());
                        if sub.opacity().get() >= 0.9999 && sub.blend_mode() == usvg::BlendMode::Normal {
                            render_tree_group(sub, root_tx, child_parent_tx, pixmap);
                        } else {
                            let mut sub_pix = Pixmap::new(pixmap.width(), pixmap.height()).unwrap();
                            render_tree_group(sub, root_tx, child_parent_tx, &mut sub_pix.as_mut());
                            let paint = PixmapPaint {
                                opacity: sub.opacity().get(),
                                blend_mode: match sub.blend_mode() {
                                    usvg::BlendMode::Normal => BlendMode::SourceOver,
                                    usvg::BlendMode::Multiply => BlendMode::Multiply,
                                    usvg::BlendMode::Screen => BlendMode::Screen,
                                    usvg::BlendMode::Overlay => BlendMode::Overlay,
                                    usvg::BlendMode::Darken => BlendMode::Darken,
                                    usvg::BlendMode::Lighten => BlendMode::Lighten,
                                    usvg::BlendMode::ColorDodge => BlendMode::ColorDodge,
                                    usvg::BlendMode::ColorBurn => BlendMode::ColorBurn,
                                    usvg::BlendMode::HardLight => BlendMode::HardLight,
                                    usvg::BlendMode::SoftLight => BlendMode::SoftLight,
                                    usvg::BlendMode::Difference => BlendMode::Difference,
                                    usvg::BlendMode::Exclusion => BlendMode::Exclusion,
                                    usvg::BlendMode::Hue => BlendMode::Hue,
                                    usvg::BlendMode::Saturation => BlendMode::Saturation,
                                    usvg::BlendMode::Color => BlendMode::Color,
                                    usvg::BlendMode::Luminosity => BlendMode::Luminosity,
                                    usvg::BlendMode::PlusLighter => BlendMode::Plus,
                                },
                                quality: resvg::tiny_skia::FilterQuality::Nearest,
                            };
                            pixmap.draw_pixmap(0, 0, sub_pix.as_ref(), &paint, Transform::identity(), None);
                        }
                    } else if let Some(bbox) = node.abs_layer_bounding_box() {
                        let tx = root_tx.pre_concat(parent_tx).pre_translate(bbox.x(), bbox.y());
                        resvg::render_node(node, tx, pixmap);
                    }
                }
                _ => {
                    if let Some(bbox) = node.abs_layer_bounding_box() {
                        let tx = root_tx.pre_concat(parent_tx).pre_translate(bbox.x(), bbox.y());
                        resvg::render_node(node, tx, pixmap);
                    }
                }
            }
        }
    }

    fn render_svg(svg: &str, width: u32, height: u32) -> resvg::tiny_skia::Pixmap {
        let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("SVG parses with usvg");
        let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height).unwrap();
        let sx = width as f32 / tree.size().width();
        let sy = height as f32 / tree.size().height();
        let root_tx = resvg::tiny_skia::Transform::from_scale(sx, sy);
        render_tree_group(tree.root(), root_tx, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
        pixmap
    }

    fn banded_source(extent: [u32; 2], bands: &[[u8; 4]]) -> layer_core::color::source::SourceImage {
        let interpretation = layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Rgba,
            depth: layer_core::color::SampleDepth::U8,
            profile: layer_core::color::ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new(extent, interpretation, 1 << 20).unwrap();
        let row: Vec<u8> = (0..extent[0] as usize).flat_map(|x| bands[x * bands.len() / extent[0] as usize]).collect();
        for _ in 0..extent[1] {
            builder.push_row(&row).unwrap();
        }
        builder.finish().unwrap()
    }

    fn export<const N: usize>(host: &mut NativeHost, recipes: [ExportRecipe; N]) -> [Vec<u8>; N] {
        host.session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
        let request = host.session.state().requests.last().unwrap().id;
        let mut task = ExportTask::capture(&host.session, request, "Art.capy", RgbSpace::Srgb).unwrap();
        let written = recipes.map(|recipe| {
            task.configure(recipe).unwrap();
            let mut bytes = Cursor::new(Vec::new());
            task.write(&mut bytes, Default::default()).unwrap();
            bytes.into_inner()
        });
        host.session.complete_document_request(request, Ok(false)).unwrap();
        written
    }

    fn svg_recipe() -> ExportRecipe {
        ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Svg)).recipe
    }

    fn export_svg(host: &mut NativeHost) -> String {
        let [svg] = export(host, [svg_recipe()]);
        String::from_utf8(svg).unwrap()
    }

    #[test]
    fn svg_export_matches_the_render_for_every_blend_mode_in_both_blend_spaces() {
        let mut failures = Vec::new();
        for space in BlendSpace::ALL {
            let mut document = Document::new(
                layer_core::authored::PortableId::random(),
                32,
                32,
                DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
            );
            crate::test_support::composition_mut(&mut document).blend = space;
            let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
            let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
            *host.session = UiSession::new(Renderer(Some(gpu.into())), document, [32, 32], layer_ui::Platform::Mac).unwrap();
            host.session.import_layer_source("Below", banded_source([32, 32], &[[8, 140, 200, 255], [120, 140, 200, 255]])).unwrap();
            host.session.import_layer_source("Above", banded_source([32, 32], &[[255, 90, 60, 255], [20, 60, 30, 255]])).unwrap();
            let above = host.session.state().layers.iter().find(|l| l.label == "Above").unwrap().id;
            for blend in LayerBlend::ALL.into_iter().filter(|&b| b != LayerBlend::PassThrough) {
                host.session.dispatch(UiAction::Layer { action: LayerAction::Blend { id: above, value: blend as u32 } }).unwrap();
                let [svg, png] = export(&mut host, [svg_recipe(), ExportRecipe::web_share()]);
                let svg = render_svg(&String::from_utf8(svg).unwrap(), 32, 32);
                let render = resvg::tiny_skia::Pixmap::decode_png(&png).unwrap();
                let [svg, render] = [&svg, &render].map(|p| [8, 24].map(|x| p.pixel(x, 16).map(|c| [c.red(), c.green(), c.blue()]).unwrap()));
                if svg.as_flattened().iter().zip(render.as_flattened()).any(|(a, b)| a.abs_diff(*b) > 3) {
                    failures.push(format!("{space:?} {blend:?}: SVG {svg:?}, render {render:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn svg_export_preserves_vectors_paint_blend_opacity_masks_hidden_and_units_and_matches_render() {
        let mut document = Document::new(
            layer_core::authored::PortableId::random(),
            128,
            96,
            DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut document).blend = BlendSpace::Perceptual;
        crate::test_support::composition_mut(&mut document).resolution = Some(ImageResolution::ppi(64));

        let mut editor = Editor::new(document);
        let blue = Paint::color(RgbColor::new(RgbSpace::Srgb, [0.1, 0.3, 0.85, 1.0]).unwrap());
        let orange = Paint::color(RgbColor::new(RgbSpace::Srgb, [0.95, 0.45, 0.1, 1.0]).unwrap());
        let green = Paint::color(RgbColor::new(RgbSpace::Srgb, [0.1, 0.7, 0.25, 1.0]).unwrap());

        let rect_shape = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [64., 48.], size: [72., 48.], rotation: 0. };
        let mut rect_stroke = Stroke::new(orange.clone(), 6.0);
        rect_stroke.cap = Cap::Square;
        rect_stroke.join = Join::Bevel;
        rect_stroke.miter_limit = 6.0;
        let rect_item = PathItem {
            shape: Some(Arc::new(rect_shape)),
            ..PathItem::new(
                ItemId(1),
                Arc::new(rect_shape.geometry().unwrap()),
                Arc::new(Style::new(vec![
                    PaintEntry::Fill(Fill { paint: blue, unknown: None }),
                    PaintEntry::Stroke(rect_stroke),
                ])),
            )
        };

        let mut profile_stroke = Stroke::new(green, 10.0);
        profile_stroke.cap = Cap::Round;
        profile_stroke.join = Join::Round;
        profile_stroke.profile = Some(Arc::new(
            WidthProfile::new(vec![
                WidthKnot::new(0, 0.0, 0.2, 0.2),
                WidthKnot::new(0, 0.5, 1.0, 1.0),
                WidthKnot::new(0, 1.0, 0.3, 0.3),
            ])
            .unwrap(),
        ));
        let line_item = PathItem::new(
            ItemId(2),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([16., 76.]), Anchor::corner([112., 76.])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(profile_stroke)])),
        );

        let mut hidden_item = PathItem::new(
            ItemId(3),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([0., 0.]), Anchor::corner([128., 96.])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: orange, unknown: None })])),
        );
        hidden_item.hidden = true;

        let object = VectorObject::from_records(vec![Record::Path(line_item), Record::Path(rect_item), Record::Path(hidden_item)]);
        let (_, edit) = editor.document().create_vector_layer_edit("Vector", object, None, 0).unwrap();
        editor.perform(edit).unwrap();

        let hidden_shape = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [64., 48.], size: [128., 96.], rotation: 0. };
        let hidden_path = PathItem::new(
            ItemId(10),
            Arc::new(hidden_shape.geometry().unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [1., 0., 1., 1.]).unwrap()),
                unknown: None,
            })])),
        );
        let (_, edit) = editor.document().create_vector_layer_edit("Hidden", VectorObject::from_records(vec![Record::Path(hidden_path)]), None, 0).unwrap();
        editor.perform(edit).unwrap();

        let mask_rect = LiveShape { kind: ShapeKind::Rectangle { radii: [0.; 4] }, center: [104., 22.], size: [24., 24.], rotation: 0. };
        let mask_path = PathItem::new(
            ItemId(20),
            Arc::new(mask_rect.geometry().unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [0.8, 0.1, 0.2, 1.]).unwrap()),
                unknown: None,
            })])),
        );
        let (_, edit) = editor.document().create_vector_layer_edit("Masked", VectorObject::from_records(vec![Record::Path(mask_path)]), None, 0).unwrap();
        editor.perform(edit).unwrap();

        let document = editor.document().clone();
        let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(
            Renderer(Some(gpu.into())),
            document,
            [128, 96],
            layer_ui::Platform::Mac,
        )
        .unwrap();

        let layer_id = |host: &NativeHost, name: &str| host.session.state().layers.iter().find(|l| l.label == name).unwrap().id;
        let vec_token = layer_id(&host, "Vector");
        host.session.dispatch(UiAction::SetLayerOpacity { id: Some(vec_token), opacity: 0.8 }).unwrap();
        host.session.dispatch(UiAction::Layer { action: LayerAction::Blend { id: vec_token, value: LayerBlend::Multiply as u32 } }).unwrap();
        let hidden_token = layer_id(&host, "Hidden");
        host.session.dispatch(UiAction::SetLayerVisibility { id: hidden_token, visible: false }).unwrap();
        let masked_token = layer_id(&host, "Masked");
        host.session.dispatch(UiAction::Layer { action: LayerAction::AddMask { id: masked_token, replace: false } }).unwrap();

        host.session.import_layer_source("Painted", banded_source([32, 24], &[[40, 120, 220, 255]])).unwrap();

        host.session.dispatch(UiAction::Invoke { command: CommandId::ExportDocument }).unwrap();
        let request = host.session.state().requests.last().unwrap().id;
        let mut task = ExportTask::capture(&host.session, request, "Art.capy", RgbSpace::Srgb).unwrap();

        let svg_recipe = ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Svg)).recipe;
        task.configure(svg_recipe).unwrap();
        let mut svg_bytes = Cursor::new(Vec::new());
        task.write(&mut svg_bytes, Default::default()).unwrap();
        let svg = String::from_utf8(svg_bytes.into_inner()).unwrap();

        assert!(svg.contains("width=\"2in\" height=\"1.5in\" viewBox=\"0 0 128 96\""), "physical units + viewBox:\n{svg}");
        assert!(svg.contains("stroke-linecap=\"square\""), "constant stroke cap:\n{svg}");
        assert!(svg.contains("stroke-linejoin=\"bevel\""), "constant stroke join:\n{svg}");
        assert!(svg.contains("fill-rule=\"nonzero\""), "fill rule:\n{svg}");
        assert!(svg.contains("mix-blend-mode:multiply"), "CSS blend mode:\n{svg}");
        assert!(svg.contains("opacity=\"0.8\""), "layer opacity:\n{svg}");
        assert!(svg.contains("data:image/png;base64,"), "embedded PNG for paint and masked layer:\n{svg}");
        assert!(!svg.contains("#ff00ff"), "hidden layer omitted");

        let svg_pix = render_svg(&svg, 128, 96);

        let png_recipe = ExportRecipe::web_share();
        task.configure(png_recipe).unwrap();
        let mut png_bytes = Cursor::new(Vec::new());
        task.write(&mut png_bytes, Default::default()).unwrap();
        let ref_pix = resvg::tiny_skia::Pixmap::decode_png(&png_bytes.into_inner()).unwrap();

        assert_eq!(svg_pix.data().len(), ref_pix.data().len());
        let mut diff_sum = 0u64;
        let mut large_diffs = 0usize;
        for (a, b) in svg_pix.data().as_chunks::<4>().0.iter().zip(ref_pix.data().as_chunks::<4>().0) {
            let max_ch = (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
            diff_sum += u64::from(max_ch);
            if max_ch > 18 {
                large_diffs += 1;
            }
        }
        let mean_diff = diff_sum as f64 / (128. * 96.);
        assert!(mean_diff < 2.5, "mean pixel channel diff too high: {mean_diff:.2}");
        assert!(large_diffs < (128 * 96) / 25, "too many mismatched pixels ({large_diffs})");

        let px_recipe = ExportRecipe {
            resolution: ExportResolution::Omit,
            ..ExportRecipe::web_share().draft_canonical(ExportDraftAction::Format(ExportFormat::Svg)).recipe
        };
        task.configure(px_recipe).unwrap();
        let mut px_bytes = Cursor::new(Vec::new());
        task.write(&mut px_bytes, Default::default()).unwrap();
        let px_svg = String::from_utf8(px_bytes.into_inner()).unwrap();
        assert!(px_svg.contains("width=\"128\" height=\"96\" viewBox=\"0 0 128 96\""), "pixel dimensions:\n{px_svg}");
    }

    #[test]
    fn svg_export_skips_empty_paint_layers() {
        let document = Document::new(
            layer_core::authored::PortableId::random(),
            128,
            96,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let mut editor = Editor::new(document);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[Anchor::corner([16., 48.]), Anchor::corner([112., 48.])], false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(
                Paint::color(RgbColor::new(RgbSpace::Srgb, [0.1, 0.1, 0.1, 1.0]).unwrap()),
                8.0,
            ))])),
        );
        let (_, edit) = editor.document().create_vector_layer_edit("Vector 1", VectorObject::from_records(vec![Record::Path(line)]), None, 0).unwrap();
        editor.perform(edit).unwrap();

        let document = editor.document().clone();
        let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), document, [128, 96], layer_ui::Platform::Mac).unwrap();

        let svg = export_svg(&mut host);
        assert!(svg.contains("<path "), "vector path exported:\n{svg}");
        assert!(!svg.contains("<image "), "empty paint layers must not emit embedded PNGs:\n{svg}");
    }

    fn embedded_pngs(svg: &str) -> Vec<Vec<u8>> {
        fn collect(group: &resvg::usvg::Group, out: &mut Vec<Vec<u8>>) {
            for node in group.children() {
                match node {
                    resvg::usvg::Node::Image(img) if img.is_visible() => {
                        if let resvg::usvg::ImageKind::PNG(data) = img.kind() {
                            out.push(data.as_ref().clone());
                        }
                    }
                    resvg::usvg::Node::Group(sub) => collect(sub, out),
                    _ => {}
                }
            }
        }
        let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("SVG parses");
        let mut out = Vec::new();
        collect(tree.root(), &mut out);
        out
    }

    fn png_chunk_types(png: &[u8]) -> Vec<[u8; 4]> {
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let mut rest = &png[8..];
        let mut types = Vec::new();
        while rest.len() >= 12 {
            let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let kind: [u8; 4] = rest[4..8].try_into().unwrap();
            types.push(kind);
            rest = &rest[12 + len..];
        }
        types
    }

    fn minimal_artist_exif(artist: &str) -> Vec<u8> {
        let mut value = artist.as_bytes().to_vec();
        value.push(0);
        let mut block = Vec::new();
        block.extend_from_slice(b"II");
        block.extend_from_slice(&42u16.to_le_bytes());
        block.extend_from_slice(&8u32.to_le_bytes());
        block.extend_from_slice(&1u16.to_le_bytes());
        block.extend_from_slice(&0x013Bu16.to_le_bytes());
        block.extend_from_slice(&2u16.to_le_bytes());
        block.extend_from_slice(&(value.len() as u32).to_le_bytes());
        block.extend_from_slice(&26u32.to_le_bytes());
        block.extend_from_slice(&0u32.to_le_bytes());
        block.extend_from_slice(&value);
        block
    }

    #[test]
    fn svg_embedded_images_omit_photo_metadata_and_print_density() {
        let mut document = Document::new(
            layer_core::authored::PortableId::random(),
            32,
            32,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut document).resolution = Some(ImageResolution::ppi(300));
        let xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator><rdf:Seq><rdf:li>Private Artist</rdf:li></rdf:Seq></dc:creator></rdf:Description></rdf:RDF></x:xmpmeta>"#.to_vec();
        document.artwork.metadata = Arc::new(layer_core::PhotoMetadata {
            exif: Some(minimal_artist_exif("Private Artist").into()),
            xmp: Some(xmp.into()),
            iptc: None,
        });
        let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), document, [32, 32], layer_ui::Platform::Mac).unwrap();
        host.session.import_layer_source("Painted", banded_source([32, 32], &[[40, 120, 220, 255]])).unwrap();

        let svg = export_svg(&mut host);
        let pngs = embedded_pngs(&svg);
        assert!(!pngs.is_empty(), "expected embedded PNG in SVG:\n{svg}");
        for png in pngs {
            let chunks = png_chunk_types(&png);
            for forbidden in [b"eXIf", b"iTXt", b"tEXt", b"zTXt", b"pHYs"] {
                assert!(
                    !chunks.contains(forbidden),
                    "embedded PNG must not contain {:?}, found chunks: {:?}",
                    std::str::from_utf8(forbidden).unwrap(),
                    chunks.iter().map(|c| std::str::from_utf8(c).unwrap_or("?")).collect::<Vec<_>>()
                );
            }
            let decoded = layer_color::photo::read_photo(Cursor::new(&png), layer_ui::photo_decode_limits()).unwrap();
            assert_eq!(decoded.resolution, None);
        }
    }

    fn solid_rect_object(size: [f64; 2], color: [f32; 4]) -> VectorObject {
        let shape = LiveShape {
            kind: ShapeKind::Rectangle { radii: [0.; 4] },
            center: [size[0] / 2., size[1] / 2.],
            size,
            rotation: 0.,
        };
        let item = PathItem::new(
            ItemId(1),
            Arc::new(shape.geometry().unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
                paint: Paint::color(RgbColor::new(RgbSpace::Srgb, color).unwrap()),
                unknown: None,
            })])),
        );
        VectorObject::from_records(vec![Record::Path(item)])
    }

    #[test]
    fn svg_export_embeds_lit_paper_texture_and_keeps_flat_paper_as_rect() {
        let mut document = Document::new(
            layer_core::authored::PortableId::random(),
            64,
            64,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut document).blend = BlendSpace::Perceptual;
        let rough = layer_core::paper::built_in_paper("rough").unwrap().texture.clone();
        let paper_occ = document.bottom_paper().unwrap();
        let paper_eh = document.scene().effect_handle(paper_occ).unwrap();
        {
            let app = document.artwork.effects.get_mut(paper_eh).unwrap();
            let mut inst = layer_core::EffectInstance { program: app.program.clone(), values: app.values.clone() };
            inst.set("texture", layer_core::EffectValue::Texture(rough)).unwrap();
            inst.set(layer_core::paper::RELIEF, layer_core::EffectValue::Number(150.0)).unwrap();
            inst.set(layer_core::paper::THROUGH_PAINT, layer_core::EffectValue::Number(100.0)).unwrap();
            app.values = inst.values;
        }
        let mut editor = Editor::new(document);
        let (_, edit) = editor.document().create_vector_layer_edit(
            "Shape",
            solid_rect_object([24., 24.], [0.2, 0.4, 0.8, 1.0]),
            None,
            0,
        ).unwrap();
        editor.perform(edit).unwrap();
        let document = editor.document().clone();

        let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), document, [64, 64], layer_ui::Platform::Mac).unwrap();
        let paint_id = host.session.state().layers.iter().find(|l| l.label == "Layer 1").unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: paint_id, extend: false, toggle: false } }).unwrap();
        host.session.import_layer_source("Painted", banded_source([64, 64], &[[130, 130, 130, 255]])).unwrap();

        let lit_svg = export_svg(&mut host);
        assert!(lit_svg.contains("<path "), "vector shape above lit paper must stay editable:\n{lit_svg}");
        let pngs = embedded_pngs(&lit_svg);
        assert_eq!(pngs.len(), 2, "expected lit paper PNG and paint PNG:\n{lit_svg}");
        let paper_pix = resvg::tiny_skia::Pixmap::decode_png(&pngs[0]).unwrap();
        let (min_r, max_r) = paper_pix.pixels().iter().fold((255u8, 0u8), |(lo, hi), p| (lo.min(p.red()), hi.max(p.red())));
        assert!(max_r - min_r >= 4, "embedded lit paper PNG must have visible texture shading, got range {min_r}..{max_r}");
        let paint_pix = resvg::tiny_skia::Pixmap::decode_png(&pngs[1]).unwrap();
        let (pmin, pmax) = paint_pix.pixels().iter().fold((255u8, 0u8), |(lo, hi), p| (lo.min(p.red()), hi.max(p.red())));
        assert_eq!(pmax - pmin, 0, "paint above lit paper must stay unshaded, got range {pmin}..{pmax}");

        let mut flat_doc = Document::new(
            layer_core::authored::PortableId::random(),
            64,
            64,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        flat_doc.set_paper_relief(0.0);
        let (_, edit) = flat_doc.create_vector_layer_edit(
            "Shape",
            solid_rect_object([24., 24.], [0.2, 0.4, 0.8, 1.0]),
            None,
            0,
        ).unwrap();
        flat_doc.apply(edit).unwrap();
        let flat_gpu = WgpuRasterizer::new_native_headless(flat_doc.composition().color).unwrap();
        *host.session = UiSession::new(Renderer(Some(flat_gpu.into())), flat_doc, [64, 64], layer_ui::Platform::Mac).unwrap();
        let flat_svg = export_svg(&mut host);
        assert!(flat_svg.contains("<rect "), "flat paper must remain a rect:\n{flat_svg}");
        assert!(!flat_svg.contains("<image "), "flat paper with vector shape must emit no PNG:\n{flat_svg}");
    }

    fn assert_svg_matches_png_at(host: &mut NativeHost, size: u32, [x, y]: [u32; 2], label: &str) -> String {
        let [svg, png] = export(host, [svg_recipe(), ExportRecipe::web_share()]);
        let svg_str = String::from_utf8(svg).unwrap();
        let svg_pix = render_svg(&svg_str, size, size);
        let ref_pix = resvg::tiny_skia::Pixmap::decode_png(&png).unwrap();
        let s = svg_pix.pixel(x, y).unwrap();
        let r = ref_pix.pixel(x, y).unwrap();
        let a = [s.red(), s.green(), s.blue(), s.alpha()];
        let b = [r.red(), r.green(), r.blue(), r.alpha()];
        assert!(
            a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 3),
            "{label} diverged: SVG {a:?} vs PNG {b:?}"
        );
        svg_str
    }

    #[test]
    fn svg_export_passthrough_folder_composites_against_backdrop() {
        let mut document = Document::new(
            layer_core::authored::PortableId::random(),
            32,
            32,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut document).blend = BlendSpace::Perceptual;
        let gpu = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), document, [32, 32], layer_ui::Platform::Mac).unwrap();
        host.session.import_layer_source("Backdrop", banded_source([32, 32], &[[220, 140, 80, 255]])).unwrap();
        let mut with_shape = host.session.document_snapshot().unwrap();
        let (_, edit) = with_shape.create_vector_layer_edit(
            "Shape",
            solid_rect_object([32., 32.], [0.25, 0.7, 0.9, 1.0]),
            None,
            0,
        ).unwrap();
        with_shape.apply(edit).unwrap();
        let gpu2 = WgpuRasterizer::new_native_headless(with_shape.composition().color).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu2.into())), with_shape, [32, 32], layer_ui::Platform::Mac).unwrap();
        let shape = host.session.state().layers.iter().find(|l| l.label == "Shape").unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::Blend { id: shape, value: LayerBlend::Multiply as u32 } }).unwrap();
        host.session.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: shape, extend: false, toggle: false } }).unwrap();
        host.session.dispatch(UiAction::Layer { action: LayerAction::GroupSelected }).unwrap();
        let group = host.session.state().layers.iter().find(|l| l.group).unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::Blend { id: group, value: LayerBlend::PassThrough as u32 } }).unwrap();
        host.session.dispatch(UiAction::SetLayerOpacity { id: Some(group), opacity: 0.5 }).unwrap();
        assert_svg_matches_png_at(&mut host, 32, [16, 16], "50% PassThrough folder with Multiply shape");

        let mut adj_doc = Document::new(
            layer_core::authored::PortableId::random(),
            32,
            32,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut adj_doc).blend = BlendSpace::Perceptual;
        let invert = layer_core::bundled_effect_catalog().get("invert").unwrap().program.clone();
        let invert_app = layer_core::EffectApplication::new(invert, Vec::new(), [32, 32]);
        let invert_eh = adj_doc.artwork.effects.insert(layer_core::authored::PortableId::random(), invert_app).unwrap();
        let invert_occ = adj_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Effect(invert_eh), "Invert"),
        ).unwrap();
        let group_stack = adj_doc.artwork.stacks.insert(
            layer_core::authored::PortableId::random(),
            layer_core::authored::Stack { entries: vec![invert_occ] },
        ).unwrap();
        let mut group_occ_val = layer_core::Occurrence::new(OccurrenceContent::Stack(group_stack), "PassGroup");
        group_occ_val.blend = LayerBlend::PassThrough;
        let group_occ = adj_doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), group_occ_val).unwrap();
        let root_stack = adj_doc.artwork.compositions.get(adj_doc.artwork.root).unwrap().result;
        adj_doc.artwork.stacks.get_mut(root_stack).unwrap().entries.insert(0, group_occ);
        let adj_doc = Document::from_artwork(adj_doc.artwork).unwrap();

        let adj_gpu = WgpuRasterizer::new_native_headless(adj_doc.composition().color).unwrap();
        *host.session = UiSession::new(Renderer(Some(adj_gpu.into())), adj_doc, [32, 32], layer_ui::Platform::Mac).unwrap();
        let bottom = host.session.state().layers.iter().find(|l| l.label == "Layer 1").unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: bottom, extend: false, toggle: false } }).unwrap();
        host.session.import_layer_source("Backdrop", banded_source([32, 32], &[[200, 120, 60, 255]])).unwrap();
        assert_svg_matches_png_at(&mut host, 32, [16, 16], "100% PassThrough folder with Invert adjustment");

        let mut iso_doc = Document::new(
            layer_core::authored::PortableId::random(),
            32,
            32,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut iso_doc).blend = BlendSpace::Perceptual;
        let below_vec = iso_doc.artwork.vectors.insert(
            layer_core::authored::PortableId::random(),
            solid_rect_object([32., 32.], [0.8, 0.2, 0.2, 1.0]),
        ).unwrap();
        let below_occ = iso_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Vector(below_vec), "BelowIso"),
        ).unwrap();
        let inner_vec = iso_doc.artwork.vectors.insert(
            layer_core::authored::PortableId::random(),
            solid_rect_object([32., 32.], [0.2, 0.8, 0.2, 1.0]),
        ).unwrap();
        let inner_occ = iso_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Vector(inner_vec), "Inner"),
        ).unwrap();
        let invert = layer_core::bundled_effect_catalog().get("invert").unwrap().program.clone();
        let invert_eh = iso_doc.artwork.effects.insert(
            layer_core::authored::PortableId::random(),
            layer_core::EffectApplication::new(invert, Vec::new(), [32, 32]),
        ).unwrap();
        let invert_occ = iso_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Effect(invert_eh), "Invert"),
        ).unwrap();
        let pass_stack = iso_doc.artwork.stacks.insert(
            layer_core::authored::PortableId::random(),
            layer_core::authored::Stack { entries: vec![invert_occ] },
        ).unwrap();
        let mut pass_occ_val = layer_core::Occurrence::new(OccurrenceContent::Stack(pass_stack), "PassInsideIso");
        pass_occ_val.blend = LayerBlend::PassThrough;
        let pass_occ = iso_doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), pass_occ_val).unwrap();
        let iso_stack = iso_doc.artwork.stacks.insert(
            layer_core::authored::PortableId::random(),
            layer_core::authored::Stack { entries: vec![pass_occ, inner_occ] },
        ).unwrap();
        let iso_occ = iso_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Stack(iso_stack), "Isolated"),
        ).unwrap();
        let root_stack = iso_doc.artwork.compositions.get(iso_doc.artwork.root).unwrap().result;
        let root_entries = &mut iso_doc.artwork.stacks.get_mut(root_stack).unwrap().entries;
        root_entries.insert(0, below_occ);
        root_entries.insert(0, iso_occ);
        let iso_doc = Document::from_artwork(iso_doc.artwork).unwrap();
        let iso_gpu = WgpuRasterizer::new_native_headless(iso_doc.composition().color).unwrap();
        *host.session = UiSession::new(Renderer(Some(iso_gpu.into())), iso_doc, [32, 32], layer_ui::Platform::Mac).unwrap();
        let iso_svg = assert_svg_matches_png_at(&mut host, 32, [16, 16], "PassThrough inside isolated folder");
        assert!(iso_svg.contains("<path "), "vector below isolated folder must stay editable:\n{iso_svg}");

        let mut normal_doc = Document::new(
            layer_core::authored::PortableId::random(),
            32,
            32,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        crate::test_support::composition_mut(&mut normal_doc).blend = BlendSpace::Perceptual;
        let under_vec = normal_doc.artwork.vectors.insert(
            layer_core::authored::PortableId::random(),
            solid_rect_object([32., 32.], [0.85, 0.3, 0.2, 1.0]),
        ).unwrap();
        let under_occ = normal_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Vector(under_vec), "Under"),
        ).unwrap();
        let over_vec = normal_doc.artwork.vectors.insert(
            layer_core::authored::PortableId::random(),
            solid_rect_object([32., 32.], [0.15, 0.45, 0.9, 1.0]),
        ).unwrap();
        let over_occ = normal_doc.artwork.occurrences.insert(
            layer_core::authored::PortableId::random(),
            layer_core::Occurrence::new(OccurrenceContent::Vector(over_vec), "Over"),
        ).unwrap();
        let pass_stack = normal_doc.artwork.stacks.insert(
            layer_core::authored::PortableId::random(),
            layer_core::authored::Stack { entries: vec![over_occ] },
        ).unwrap();
        let mut pass_occ_val = layer_core::Occurrence::new(OccurrenceContent::Stack(pass_stack), "PassNormal");
        pass_occ_val.blend = LayerBlend::PassThrough;
        pass_occ_val.opacity = 0.5;
        let pass_occ = normal_doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), pass_occ_val).unwrap();
        let root_stack = normal_doc.artwork.compositions.get(normal_doc.artwork.root).unwrap().result;
        let root_entries = &mut normal_doc.artwork.stacks.get_mut(root_stack).unwrap().entries;
        root_entries.insert(0, under_occ);
        root_entries.insert(0, pass_occ);
        let normal_doc = Document::from_artwork(normal_doc.artwork).unwrap();
        let normal_gpu = WgpuRasterizer::new_native_headless(normal_doc.composition().color).unwrap();
        *host.session = UiSession::new(Renderer(Some(normal_gpu.into())), normal_doc, [32, 32], layer_ui::Platform::Mac).unwrap();
        let normal_svg = assert_svg_matches_png_at(&mut host, 32, [16, 16], "50% PassThrough folder with Normal shape");
        assert_eq!(normal_svg.matches("<path ").count(), 2, "both shapes must stay editable paths:\n{normal_svg}");
        assert!(!normal_svg.contains("<image "), "Normal-only 50% PassThrough folder must emit no PNG:\n{normal_svg}");
    }
}
