use layer_color::photo::{DeliveryMetadata, ExportMetadata, MetadataKeep};
use layer_core::authored::vector::{Cap, FillRule, Join, PaintEntry, PathGeometry, PathItem, Stroke};
use layer_core::authored::{Affine64, OccurrenceContent, OccurrenceHandle, SceneIndex, SceneSnapshot, SceneView, VectorHandle};
use layer_core::color::{RgbColor, RgbSpace};
use layer_core::{BlendSpace, EffectKind, ImageResolution, LayerBlend, MemoryBudget, MemoryReservation, ResolutionUnit};
use layer_render_wgpu::snapshot::{CaptureControl, SnapshotRenderer};
use layer_ui::{ColorFeatureError, ExportBackground, ExportRecipe, ExportResolution};
pub use layer_ui::{SvgExportReport, SvgShapeNotice, SvgShapeReason, SvgTextMode, inspect_svg_text};
use crate::svg_text::SvgIds;
use std::fmt::Write as _;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

const YIELD_SLICE: Duration = Duration::from_millis(4);
const PATH_YIELD_STEP: usize = 256;
const FLATTEN_CHUNK_BYTES: usize = 256 * 1024;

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

fn write_num(out: &mut String, v: f64) {
    let v = if v.abs() < 1e-4 { 0. } else { v };
    let rounded = (v * 1000.).round() / 1000.;
    let start = out.len();
    let _ = write!(out, "{rounded:.3}");
    while out.len() > start && out.ends_with('0') {
        out.pop();
    }
    if out.len() > start && out.ends_with('.') {
        out.pop();
    }
    if &out[start..] == "-0" || out.len() == start {
        out.truncate(start);
        out.push('0');
    }
}

pub(crate) fn write_pt(out: &mut String, p: [f64; 2]) {
    out.push(' ');
    write_num(out, p[0]);
    out.push(' ');
    write_num(out, p[1]);
}

pub(crate) fn fmt_num(v: f64) -> String {
    let mut s = String::new();
    write_num(&mut s, v);
    s
}

pub(crate) fn fmt_opacity(v: f64) -> String {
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

pub(crate) fn srgb_hex_alpha(color: RgbColor) -> Option<(String, f64)> {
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

pub(crate) fn cap_attr(cap: Cap) -> &'static str {
    match cap {
        Cap::Butt => "butt",
        Cap::Round => "round",
        Cap::Square => "square",
    }
}

pub(crate) fn join_attr(join: Join) -> &'static str {
    match join {
        Join::Miter => "miter",
        Join::Round => "round",
        Join::Bevel => "bevel",
    }
}

pub(crate) fn fill_rule_attr(rule: FillRule) -> &'static str {
    match rule {
        FillRule::NonZero => "nonzero",
        FillRule::EvenOdd => "evenodd",
    }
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

pub(crate) fn fmt_matrix_num(v: f64) -> String {
    if v == 0. { "0".into() } else { format!("{v}") }
}

fn vector_layer_open(offset: [f64; 2], transform: Affine64, opacity: f32, blend: Option<&str>) -> String {
    let mut open = String::from("<g");
    if !transform.is_identity() {
        let [a, b, c, d, e, f] = transform.0;
        let _ = write!(
            open,
            " transform=\"matrix({},{},{},{},{},{})\"",
            fmt_matrix_num(a),
            fmt_matrix_num(b),
            fmt_matrix_num(c),
            fmt_matrix_num(d),
            fmt_matrix_num(e + offset[0]),
            fmt_matrix_num(f + offset[1]),
        );
    } else if offset[0].abs() > 1e-4 || offset[1].abs() > 1e-4 {
        let _ = write!(open, " transform=\"translate({},{})\"", fmt_num(offset[0]), fmt_num(offset[1]));
    }
    if opacity < 0.9999 {
        let _ = write!(open, " opacity=\"{}\"", fmt_opacity(f64::from(opacity)));
    }
    if let Some(mode) = blend {
        let _ = write!(open, " style=\"mix-blend-mode:{mode}\"");
    }
    open.push_str(">\n");
    open
}

fn picture_open(doc_extent: [u32; 2], opacity: f32, blend: Option<&str>) -> String {
    let mut open = format!("<image x=\"0\" y=\"0\" width=\"{}\" height=\"{}\"", doc_extent[0], doc_extent[1]);
    if opacity < 0.9999 {
        let _ = write!(open, " opacity=\"{}\"", fmt_opacity(f64::from(opacity)));
    }
    if let Some(mode) = blend {
        let _ = write!(open, " style=\"mix-blend-mode:{mode}\"");
    }
    open.push_str(" href=\"data:image/png;base64,");
    open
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

pub(crate) fn scoped_picture_scene(
    base: &Arc<SceneSnapshot>,
    neutralize: Option<OccurrenceHandle>,
) -> Result<Arc<SceneSnapshot>, String> {
    let Some(target) = neutralize else {
        return Ok(base.clone());
    };
    let mut artwork = base.artwork.clone();
    if let Some(occ) = artwork.occurrences.get_mut(target) {
        occ.opacity = 1.0;
        occ.blend = LayerBlend::Normal;
    }
    let index = Arc::new(SceneIndex::build(&artwork)?);
    let mut snap = SceneSnapshot::new(artwork, index, base.owner, base.revision, base.context.clone());
    snap.memory = base.memory.clone();
    #[cfg_attr(target_arch = "wasm32", expect(clippy::arc_with_non_send_sync, reason = "Shared scene ownership includes single-threaded Wasm Liquify fields"))]
    let snap = Arc::new(snap);
    Ok(snap)
}

pub(crate) fn configure_picture_renderer(
    scoped: &mut SnapshotRenderer,
    out_extent: [u32; 2],
    metadata: DeliveryMetadata,
) -> Result<(), ColorFeatureError> {
    scoped.set_output_extent(out_extent)?;
    scoped.set_output_metadata(metadata)?;
    scoped.set_shade_paper(true);
    Ok(())
}

pub(crate) struct SvgPicture {
    pub(crate) open: String,
    pub(crate) members: Vec<OccurrenceHandle>,
    pub(crate) neutralize: Option<OccurrenceHandle>,
}

pub(crate) enum SvgNode {
    Markup(String),
    VectorLayer {
        open: String,
        layer_name: String,
        vector: VectorHandle,
    },
    Group {
        open: String,
        children: Vec<SvgNode>,
    },
    Picture(SvgPicture),
}

pub(crate) struct SvgPlan {
    pub(crate) header: String,
    pub(crate) nodes: Vec<SvgNode>,
    pub(crate) text_mode: SvgTextMode,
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

fn plan_stack(
    scene: SceneView<'_>,
    parent: Option<OccurrenceHandle>,
    doc_extent: [u32; 2],
) -> Vec<SvgNode> {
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

    let mut nodes = Vec::new();
    let start = if let Some(last) = entries.iter().rposition(|&h| needs_backdrop(scene, h)) {
        let mut members = Vec::new();
        for &h in &entries[..=last] {
            collect_subtree_members(scene, h, &mut members);
        }
        nodes.push(SvgNode::Picture(SvgPicture {
            open: picture_open(doc_extent, 1.0, None),
            members,
            neutralize: None,
        }));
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
                    nodes.push(SvgNode::VectorLayer {
                        open: vector_layer_open(scene.occurrence_offset64(h), vector.transform(), occ.opacity, css_blend),
                        layer_name: occ.name.to_string(),
                        vector: vh,
                    });
                }
            }
            OccurrenceContent::Stack(_) if !modifiers => {
                let children = plan_stack(scene, Some(h), doc_extent);
                if !children.is_empty() {
                    let mut styles = Vec::new();
                    if let Some(mode) = css_blend {
                        styles.push(format!("mix-blend-mode:{mode}"));
                    }
                    if occ.blend != LayerBlend::PassThrough {
                        styles.push("isolation:isolate".into());
                    }
                    let mut open = String::from("<g");
                    if occ.opacity < 0.9999 {
                        let _ = write!(open, " opacity=\"{}\"", fmt_opacity(f64::from(occ.opacity)));
                    }
                    if !styles.is_empty() {
                        let _ = write!(open, " style=\"{}\"", styles.join(";"));
                    }
                    open.push_str(">\n");
                    nodes.push(SvgNode::Group { open, children });
                }
            }
            OccurrenceContent::Effect(_)
                if !modifiers
                    && layer_core::paper::lit_paper(scene).is_none_or(|(paper, _)| paper != h)
                    && scene.effect(h).and_then(|e| e.constant_color()).is_some() =>
            {
                let color = scene.effect(h).and_then(|e| e.constant_color()).unwrap();
                if let Some((hex, alpha)) = srgb_hex_alpha(color) && alpha > 0. {
                    let mut rect = format!("<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"{hex}\"", doc_extent[0], doc_extent[1]);
                    if alpha < 0.9999 {
                        let _ = write!(rect, " fill-opacity=\"{}\"", fmt_opacity(alpha));
                    }
                    if occ.opacity < 0.9999 {
                        let _ = write!(rect, " opacity=\"{}\"", fmt_opacity(f64::from(occ.opacity)));
                    }
                    if let Some(mode) = css_blend {
                        let _ = write!(rect, " style=\"mix-blend-mode:{mode}\"");
                    }
                    rect.push_str("/>\n");
                    nodes.push(SvgNode::Markup(rect));
                }
            }
            OccurrenceContent::Selection(_) => {}
            _ => {
                let mut members = Vec::new();
                collect_subtree_members(scene, h, &mut members);
                nodes.push(SvgNode::Picture(SvgPicture {
                    open: picture_open(doc_extent, occ.opacity, css_blend),
                    members,
                    neutralize: Some(h),
                }));
            }
        }
    }
    nodes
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

pub(crate) fn plan_svg(
    scene: SceneView<'_>,
    out_extent: [u32; 2],
    resolution: Option<ImageResolution>,
    recipe: &ExportRecipe,
) -> SvgPlan {
    let doc_extent = scene.composition().size;
    let (width_attr, height_attr) = svg_dimensions(out_extent, resolution);
    let mut header = String::new();
    let _ = writeln!(
        header,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width_attr}\" height=\"{height_attr}\" viewBox=\"0 0 {} {}\">",
        doc_extent[0], doc_extent[1]
    );
    match recipe.background {
        ExportBackground::White => {
            let _ = writeln!(header, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>", doc_extent[0], doc_extent[1]);
        }
        ExportBackground::Black => {
            let _ = writeln!(header, "<rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#000000\"/>", doc_extent[0], doc_extent[1]);
        }
        ExportBackground::Preserve => {}
    }
    let nodes = plan_stack(scene, None, doc_extent);
    SvgPlan { header, nodes, text_mode: recipe.svg_text }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_svg(
    renderer: &mut SnapshotRenderer,
    mut output: impl Write,
    recipe: &ExportRecipe,
) -> Result<(layer_color::OutputStatistics, SvgExportReport), String> {
    let scene_snap = renderer.scene().clone();
    let out_extent = renderer.output_extent();
    let plan = plan_svg(scene_snap.view(), out_extent, renderer.output_resolution(), recipe);
    let (embed, embed_metadata, control) = (embedded_png_recipe(), embedded_png_metadata(), renderer.control());
    let mut step = StepBudget { yield_turn: || std::future::ready(()), slice: None, slice_start: Instant::now() };
    let (buffer, report) = pollster::block_on(emit_plan(&plan, &scene_snap, &control, None, &mut step, async |picture: &SvgPicture| -> Result<Vec<u8>, ColorFeatureError> {
        let scoped_scene = scoped_picture_scene(&scene_snap, picture.neutralize)?;
        let mut scoped = renderer.gpu().capture_scene(scoped_scene, layer_core::authored::SceneScope::Members(picture.members.clone().into()), control.clone()).map_err(|e| e.to_string())?;
        configure_picture_renderer(&mut scoped, out_extent, embed_metadata.clone())?;
        let mut png = Vec::new();
        Ok(if scoped.output().write_visible_png(&mut png, &embed.interpretation(), embed.encoding, embed.background.matte())? {
            crate::base64::encode(&png).into_bytes()
        } else {
            Vec::new()
        })
    })).map_err(|e| e.diagnostic())?;
    for chunk in &buffer.chunks { output.write_all(chunk).map_err(|e| e.to_string())?; }
    if !buffer.current.is_empty() { output.write_all(&buffer.current).map_err(|e| e.to_string())?; }
    Ok((layer_color::OutputStatistics::default(), report))
}

fn too_large() -> ColorFeatureError { layer_ui::DRAWING_MEMORY_EXCEEDED.to_string().into() }

pub(crate) fn check_cancelled(control: &CaptureControl) -> Result<(), ColorFeatureError> {
    if control.is_cancelled() { Err("Snapshot capture cancelled".into()) } else { Ok(()) }
}

pub(crate) struct StepBudget<Y> { yield_turn: Y, slice: Option<Duration>, slice_start: Instant }
impl<Y: AsyncFnMut()> StepBudget<Y> {
    fn reset(&mut self) { if self.slice.is_some() { self.slice_start = Instant::now(); } }
    pub(crate) async fn maybe_yield(&mut self, control: &CaptureControl) -> Result<(), ColorFeatureError> {
        check_cancelled(control)?;
        if let Some(slice) = self.slice && self.slice_start.elapsed() >= slice {
            (self.yield_turn)().await;
            check_cancelled(control)?;
            self.slice_start = Instant::now();
        }
        Ok(())
    }
}

pub(crate) struct SvgBuffer<'a> {
    budget: Option<&'a MemoryBudget>,
    chunks: Vec<Vec<u8>>,
    current: Vec<u8>,
    current_reserved: u64,
    reservations: Vec<MemoryReservation>,
}
impl<'a> SvgBuffer<'a> {
    fn new(budget: Option<&'a MemoryBudget>) -> Self {
        Self { budget, chunks: Vec::new(), current: Vec::new(), current_reserved: 0, reservations: Vec::new() }
    }
    fn mark(&self) -> (usize, usize) { (self.chunks.len(), self.current.len()) }
    pub(crate) fn push_str(&mut self, text: &str) -> Result<(), ColorFeatureError> { self.push_bytes(text.as_bytes()) }
    fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), ColorFeatureError> {
        if let Some(budget) = self.budget {
            let needed = self.current.len().checked_add(bytes.len()).ok_or_else(too_large)? as u64;
            if needed > self.current_reserved {
                let exact = needed - self.current_reserved;
                let grow = needed.checked_next_power_of_two().map_or(exact, |p| p.max(4096).saturating_sub(self.current_reserved)).max(exact);
                let res = budget.admit_import(grow).or_else(|| budget.admit_import(exact)).ok_or_else(too_large)?;
                self.current_reserved = self.current_reserved.saturating_add(res.reserved_bytes());
                self.reservations.push(res);
            }
            self.current.try_reserve(bytes.len()).map_err(|_| too_large())?;
        }
        self.current.extend_from_slice(bytes);
        Ok(())
    }
    fn push_owned(&mut self, owned: Vec<u8>) -> Result<(), ColorFeatureError> {
        if owned.is_empty() { return Ok(()); }
        if let Some(budget) = self.budget {
            self.reservations.push(budget.admit_import(owned.len() as u64).ok_or_else(too_large)?);
        }
        if !self.current.is_empty() {
            self.chunks.push(std::mem::take(&mut self.current));
            self.current_reserved = 0;
        }
        self.chunks.push(owned);
        Ok(())
    }
    async fn finish<Y: AsyncFnMut()>(
        mut self, control: &CaptureControl, step: &mut StepBudget<Y>,
    ) -> Result<(Vec<u8>, Vec<MemoryReservation>), ColorFeatureError> {
        if self.chunks.is_empty() { return Ok((self.current, self.reservations)); }
        if !self.current.is_empty() { self.chunks.push(std::mem::take(&mut self.current)); }
        if self.chunks.len() == 1 { return Ok((self.chunks.pop().unwrap(), self.reservations)); }
        let total = self.chunks.iter().try_fold(0usize, |acc, c| acc.checked_add(c.len())).ok_or_else(too_large)?;
        step.maybe_yield(control).await?;
        let flat_res = self.budget.map(|b| b.admit_import(total as u64).ok_or_else(too_large)).transpose()?;
        let mut flat = Vec::new();
        flat.try_reserve_exact(total).map_err(|_| too_large())?;
        for chunk in self.chunks.drain(..) {
            for slice in chunk.chunks(FLATTEN_CHUNK_BYTES) {
                step.maybe_yield(control).await?;
                flat.extend_from_slice(slice);
            }
        }
        drop(self.reservations);
        Ok((flat, flat_res.into_iter().collect()))
    }
}

async fn geometry_path_d<'a, Y: AsyncFnMut()>(
    geometry: &PathGeometry, budget: Option<&'a MemoryBudget>, control: &CaptureControl, step: &mut StepBudget<Y>,
) -> Result<SvgBuffer<'a>, ColorFeatureError> {
    let (mut d, mut tmp, mut work) = (SvgBuffer::new(budget), String::new(), 0usize);
    for subpath in geometry.subpaths() {
        if subpath.is_empty() { continue; }
        if !d.current.is_empty() || !tmp.is_empty() { tmp.push(' '); }
        let first = subpath.anchor(0).point();
        tmp.push('M'); write_pt(&mut tmp, first);
        let seg_count = subpath.segment_count();
        if seg_count == 0 { tmp.push_str(" L"); write_pt(&mut tmp, first); continue; }
        for i in 0..seg_count {
            let seg = subpath.segment(i);
            if seg.is_line() {
                if !(subpath.closed && i + 1 == seg_count) { tmp.push_str(" L"); write_pt(&mut tmp, seg.to); }
            } else {
                tmp.push_str(" C"); write_pt(&mut tmp, seg.control[0]); write_pt(&mut tmp, seg.control[1]); write_pt(&mut tmp, seg.to);
            }
            work += 1;
            if work.is_multiple_of(PATH_YIELD_STEP) {
                d.push_str(&tmp)?; tmp.clear();
                step.maybe_yield(control).await?;
            }
        }
        if subpath.closed { tmp.push_str(" Z"); }
    }
    if !tmp.is_empty() { d.push_str(&tmp)?; }
    Ok(d)
}

async fn rings_path_d<'a, Y: AsyncFnMut()>(
    rings: &[Vec<[f64; 2]>], budget: Option<&'a MemoryBudget>, control: &CaptureControl, step: &mut StepBudget<Y>,
) -> Result<SvgBuffer<'a>, ColorFeatureError> {
    let (mut d, mut tmp, mut work) = (SvgBuffer::new(budget), String::new(), 0usize);
    for ring in rings {
        if ring.len() < 3 { continue; }
        if !d.current.is_empty() || !tmp.is_empty() { tmp.push(' '); }
        tmp.push('M'); write_pt(&mut tmp, ring[0]);
        for &p in &ring[1..] {
            tmp.push_str(" L"); write_pt(&mut tmp, p);
            work += 1;
            if work.is_multiple_of(PATH_YIELD_STEP) {
                d.push_str(&tmp)?; tmp.clear();
                step.maybe_yield(control).await?;
            }
        }
        tmp.push_str(" Z");
    }
    if !tmp.is_empty() { d.push_str(&tmp)?; }
    Ok(d)
}

async fn emit_path_item<Y: AsyncFnMut()>(
    out: &mut SvgBuffer<'_>, item: &PathItem, outline_scale: f64, control: &CaptureControl, step: &mut StepBudget<Y>,
) -> Result<(), ColorFeatureError> {
    if item.hidden { return Ok(()); }
    let d = geometry_path_d(&item.geometry, out.budget, control, step).await?;
    if d.current.is_empty() { return Ok(()); }
    let mut attrs = String::new();
    if let [PaintEntry::Fill(fill), PaintEntry::Stroke(stroke)] = item.style.entries.as_ref()
        && stroke.profile.is_none() && stroke.width > 0.
        && let (Some((f_hex, f_alpha)), Some((s_hex, s_alpha))) = (fill.paint.rgb().and_then(srgb_hex_alpha), stroke.paint.rgb().and_then(srgb_hex_alpha))
    {
        let _ = write!(attrs, "\" fill=\"{f_hex}\"");
        if f_alpha < 0.9999 { let _ = write!(attrs, " fill-opacity=\"{}\"", fmt_opacity(f_alpha)); }
        let _ = write!(attrs, " fill-rule=\"{}\"", fill_rule_attr(item.fill_rule));
        write_stroke_attrs(&mut attrs, stroke, &s_hex, s_alpha);
        attrs.push_str("/>\n");
        out.push_str("<path d=\"")?;
        out.push_bytes(&d.current)?;
        return out.push_str(&attrs);
    }
    for entry in item.style.entries.iter() {
        step.maybe_yield(control).await?;
        attrs.clear();
        match entry {
            PaintEntry::Fill(fill) => if let Some((hex, alpha)) = fill.paint.rgb().and_then(srgb_hex_alpha) && alpha > 0. {
                let _ = write!(attrs, "\" fill=\"{hex}\"");
                if alpha < 0.9999 { let _ = write!(attrs, " fill-opacity=\"{}\"", fmt_opacity(alpha)); }
                let _ = writeln!(attrs, " fill-rule=\"{}\" stroke=\"none\"/>", fill_rule_attr(item.fill_rule));
                out.push_str("<path d=\"")?;
                out.push_bytes(&d.current)?;
                out.push_str(&attrs)?;
            },
            PaintEntry::Stroke(stroke) if stroke.width > 0. => if let Some((hex, alpha)) = stroke.paint.rgb().and_then(srgb_hex_alpha) && alpha > 0. {
                if stroke.profile.is_some() {
                    let rings = item.stroke_outline(stroke, STROKE_OUTLINE_TOLERANCE / outline_scale.max(1e-3));
                    step.maybe_yield(control).await?;
                    let outline_d = rings_path_d(&rings, out.budget, control, step).await?;
                    if !outline_d.current.is_empty() {
                        let _ = write!(attrs, "\" fill=\"{hex}\"");
                        if alpha < 0.9999 { let _ = write!(attrs, " fill-opacity=\"{}\"", fmt_opacity(alpha)); }
                        attrs.push_str(" fill-rule=\"nonzero\" stroke=\"none\"/>\n");
                        out.push_str("<path d=\"")?;
                        out.push_bytes(&outline_d.current)?;
                        out.push_str(&attrs)?;
                    }
                } else {
                    let _ = write!(attrs, "\" fill=\"none\"");
                    write_stroke_attrs(&mut attrs, stroke, &hex, alpha);
                    attrs.push_str("/>\n");
                    out.push_str("<path d=\"")?;
                    out.push_bytes(&d.current)?;
                    out.push_str(&attrs)?;
                }
            },
            _ => {}
        }
    }
    Ok(())
}

async fn emit_plan<'p, 'b, R: AsyncFnMut(&'p SvgPicture) -> Result<Vec<u8>, ColorFeatureError>, Y: AsyncFnMut()>(
    plan: &'p SvgPlan, scene: &Arc<SceneSnapshot>, control: &CaptureControl, budget: Option<&'b MemoryBudget>, step: &mut StepBudget<Y>, mut render_picture: R,
) -> Result<(SvgBuffer<'b>, SvgExportReport), ColorFeatureError> {
    enum Frame<'a> { Node(&'a SvgNode), CloseGroup((usize, usize), (usize, usize)) }
    let mut out = SvgBuffer::new(budget);
    let mut ids = SvgIds::default();
    let mut report = SvgExportReport::default();
    out.push_str(&plan.header)?;
    let mut stack: Vec<Frame<'_>> = plan.nodes.iter().rev().map(Frame::Node).collect();
    while let Some(frame) = stack.pop() {
        step.maybe_yield(control).await?;
        match frame {
            Frame::CloseGroup(before, after) => if out.mark() == after {
                out.chunks.truncate(before.0);
                out.current.truncate(before.1);
            } else {
                out.push_str("</g>\n")?;
            },
            Frame::Node(SvgNode::Markup(text)) => out.push_str(text)?,
            Frame::Node(SvgNode::VectorLayer { open, layer_name, vector }) => if let Some(vector) = scene.artwork.vectors.get(*vector) {
                let outline_scale = vector.transform().max_scale();
                out.push_str(open)?;
                if vector.has_tree_or_text() {
                    crate::svg_text::emit_vector_plan(&mut out, vector, layer_name, plan.text_mode, &mut ids, &mut report, control, step).await?;
                } else {
                    for (_, item) in vector.paths().rev() {
                        step.maybe_yield(control).await?;
                        emit_path_item(&mut out, item, outline_scale, control, step).await?;
                    }
                }
                out.push_str("</g>\n")?;
            },
            Frame::Node(SvgNode::Group { open, children }) => {
                let before = out.mark();
                out.push_str(open)?;
                stack.push(Frame::CloseGroup(before, out.mark()));
                stack.extend(children.iter().rev().map(Frame::Node));
            }
            Frame::Node(SvgNode::Picture(picture)) => {
                let encoded = render_picture(picture).await?;
                step.reset();
                check_cancelled(control)?;
                if !encoded.is_empty() {
                    out.push_str(&picture.open)?;
                    out.push_owned(encoded)?;
                    out.push_str("\"/>\n")?;
                }
            }
        }
    }
    out.push_str("</svg>\n")?;
    Ok((out, report))
}

pub(crate) async fn emit_plan_async<'p, R: AsyncFnMut(&'p SvgPicture) -> Result<Vec<u8>, ColorFeatureError>, Y: AsyncFnMut()>(
    plan: &'p SvgPlan, scene: &Arc<SceneSnapshot>, control: &CaptureControl, budget: &MemoryBudget, render_picture: R, yield_turn: Y,
) -> Result<(Vec<u8>, Vec<MemoryReservation>, SvgExportReport), ColorFeatureError> {
    let mut step = StepBudget { yield_turn, slice: Some(YIELD_SLICE), slice_start: Instant::now() };
    let (buffer, report) = emit_plan(plan, scene, control, Some(budget), &mut step, render_picture).await?;
    let (bytes, reservations) = buffer.finish(control, &mut step).await?;
    Ok((bytes, reservations, report))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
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
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        let perceptual = || {
            let mut doc = Document::new(layer_core::authored::PortableId::random(), 32, 32, DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() });
            crate::test_support::composition_mut(&mut doc).blend = BlendSpace::Perceptual;
            doc
        };
        let add_vec = |doc: &mut Document, name: &str, color: [f32; 4], blend: LayerBlend| {
            let vh = doc.artwork.vectors.insert(layer_core::authored::PortableId::random(), solid_rect_object([32., 32.], color)).unwrap();
            let mut occ = layer_core::Occurrence::new(OccurrenceContent::Vector(vh), name);
            occ.blend = blend;
            doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), occ).unwrap()
        };
        let add_invert = |doc: &mut Document| {
            let invert = layer_core::bundled_effect_catalog().get("invert").unwrap().program.clone();
            let eh = doc.artwork.effects.insert(layer_core::authored::PortableId::random(), layer_core::EffectApplication::new(invert, Vec::new(), [32, 32])).unwrap();
            doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), layer_core::Occurrence::new(OccurrenceContent::Effect(eh), "Invert")).unwrap()
        };
        let add_group = |doc: &mut Document, name: &str, entries: Vec<OccurrenceHandle>, blend: LayerBlend, opacity: f32| {
            let sh = doc.artwork.stacks.insert(layer_core::authored::PortableId::random(), layer_core::authored::Stack { entries }).unwrap();
            let mut occ = layer_core::Occurrence::new(OccurrenceContent::Stack(sh), name);
            (occ.blend, occ.opacity) = (blend, opacity);
            doc.artwork.occurrences.insert(layer_core::authored::PortableId::random(), occ).unwrap()
        };
        let mount = |host: &mut NativeHost, mut doc: Document, top: &[OccurrenceHandle]| {
            let root = doc.artwork.compositions.get(doc.artwork.root).unwrap().result;
            let entries = &mut doc.artwork.stacks.get_mut(root).unwrap().entries;
            for &h in top.iter().rev() { entries.insert(0, h); }
            let doc = Document::from_artwork(doc.artwork).unwrap();
            let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            *host.session = UiSession::new(Renderer(Some(gpu.into())), doc, [32, 32], layer_ui::Platform::Mac).unwrap();
        };

        let mut mult_doc = perceptual();
        let shape = add_vec(&mut mult_doc, "Shape", [0.25, 0.7, 0.9, 1.0], LayerBlend::Multiply);
        let group = add_group(&mut mult_doc, "PassMult", vec![shape], LayerBlend::PassThrough, 0.5);
        mount(&mut host, mult_doc, &[group]);
        let bottom = host.session.state().layers.iter().find(|l| l.label == "Layer 1").unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: bottom, extend: false, toggle: false } }).unwrap();
        host.session.import_layer_source("Backdrop", banded_source([32, 32], &[[220, 140, 80, 255]])).unwrap();
        assert_svg_matches_png_at(&mut host, 32, [16, 16], "50% PassThrough folder with Multiply shape");

        let mut adj_doc = perceptual();
        let invert = add_invert(&mut adj_doc);
        let group = add_group(&mut adj_doc, "PassGroup", vec![invert], LayerBlend::PassThrough, 1.0);
        mount(&mut host, adj_doc, &[group]);
        let bottom = host.session.state().layers.iter().find(|l| l.label == "Layer 1").unwrap().id;
        host.session.dispatch(UiAction::Layer { action: LayerAction::SelectRow { id: bottom, extend: false, toggle: false } }).unwrap();
        host.session.import_layer_source("Backdrop", banded_source([32, 32], &[[200, 120, 60, 255]])).unwrap();
        assert_svg_matches_png_at(&mut host, 32, [16, 16], "100% PassThrough folder with Invert adjustment");

        let mut iso_doc = perceptual();
        let below = add_vec(&mut iso_doc, "BelowIso", [0.8, 0.2, 0.2, 1.0], LayerBlend::Normal);
        let inner = add_vec(&mut iso_doc, "Inner", [0.2, 0.8, 0.2, 1.0], LayerBlend::Normal);
        let invert = add_invert(&mut iso_doc);
        let pass = add_group(&mut iso_doc, "PassInsideIso", vec![invert], LayerBlend::PassThrough, 1.0);
        let iso = add_group(&mut iso_doc, "Isolated", vec![pass, inner], LayerBlend::Normal, 1.0);
        mount(&mut host, iso_doc, &[iso, below]);
        let iso_svg = assert_svg_matches_png_at(&mut host, 32, [16, 16], "PassThrough inside isolated folder");
        assert!(iso_svg.contains("<path "), "vector below isolated folder must stay editable:\n{iso_svg}");

        let mut normal_doc = perceptual();
        let under = add_vec(&mut normal_doc, "Under", [0.85, 0.3, 0.2, 1.0], LayerBlend::Normal);
        let over = add_vec(&mut normal_doc, "Over", [0.15, 0.45, 0.9, 1.0], LayerBlend::Normal);
        let pass = add_group(&mut normal_doc, "PassNormal", vec![over], LayerBlend::PassThrough, 0.5);
        mount(&mut host, normal_doc, &[pass, under]);
        let normal_svg = assert_svg_matches_png_at(&mut host, 32, [16, 16], "50% PassThrough folder with Normal shape");
        assert_eq!(normal_svg.matches("<path ").count(), 2, "both shapes must stay editable paths:\n{normal_svg}");
        assert!(!normal_svg.contains("<image "), "Normal-only 50% PassThrough folder must emit no PNG:\n{normal_svg}");
    }

    #[test]
    fn svg_export_carries_vector_outer_transform_and_matches_png() {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            128,
            128,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        doc.set_paper_relief(0.0);
        let square = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[[10., 10.], [30., 10.], [30., 30.], [10., 30.]].map(Anchor::corner), true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [0.2, 0.5, 0.85, 1.0]).unwrap()), unknown: None })])),
        );
        let w = Affine64([2., 0., 0., 1., 10., 5.]);
        let vec_obj = VectorObject::from_records(vec![Record::Path(square)]).with_transform(w).unwrap();
        let (_, edit) = doc.create_vector_layer_edit("Transformed", vec_obj, None, 0).unwrap();
        doc.apply(edit).unwrap();
        let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), doc, [128, 128], layer_ui::Platform::Mac).unwrap();
        let svg = assert_svg_matches_png_at(&mut host, 128, [50, 25], "transformed vector center");
        assert!(svg.contains("transform=\"matrix(2,0,0,1,10,5)\""), "{svg}");
        assert_svg_matches_png_at(&mut host, 128, [20, 20], "old unmapped coords must be empty");
    }

    #[test]
    fn long_exports_offer_the_thread_after_every_small_step() {
        let turns = std::cell::Cell::new(0usize);
        let yield_turn = || {
            turns.set(turns.get() + 1);
            std::future::ready(())
        };
        let mut step = StepBudget { yield_turn, slice: Some(Duration::ZERO), slice_start: Instant::now() };
        let control = CaptureControl::default();
        let points: Vec<[f64; 2]> = (0..100_000).map(|i| [f64::from(i % 1000), f64::from(i / 1000)]).collect();
        let anchors: Vec<Anchor> = points.iter().copied().map(Anchor::corner).collect();
        let geometry = PathGeometry::new(vec![Subpath::new(&anchors, false)]).unwrap();

        pollster::block_on(geometry_path_d(&geometry, None, &control, &mut step)).unwrap();
        assert!(turns.take() >= 100, "a path writes at most 1,000 points per step");

        pollster::block_on(rings_path_d(&[points], None, &control, &mut step)).unwrap();
        assert!(turns.take() >= 100, "an outline writes at most 1,000 points per step");

        let mut pictures = SvgBuffer::new(None);
        for _ in 0..10 {
            pictures.push_owned(vec![b'A'; 4 << 20]).unwrap();
        }
        let (bytes, _) = pollster::block_on(pictures.finish(&control, &mut step)).unwrap();
        assert_eq!(bytes.len(), 40 << 20);
        assert!(turns.take() >= 40, "pictures are copied at most 1 MiB per step");
    }

    #[test]
    fn svg_export_preserves_small_non_zero_matrix_coefficients() {
        let mut doc = Document::new(
            layer_core::authored::PortableId::random(),
            256,
            192,
            DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        doc.set_paper_relief(0.0);
        let line = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[[10., 15.], [8_000_000., 15.]].map(Anchor::corner), false)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Stroke(Stroke::new(Paint::color(RgbColor::BLACK), 10.))])),
        );
        let w = Affine64([4e-7, 0., 0., 1., 15., 7.]);
        let vec_obj = VectorObject::from_records(vec![Record::Path(line)]).with_transform(w).unwrap();
        let (_, edit) = doc.create_vector_layer_edit("Small", vec_obj, None, 0).unwrap();
        doc.apply(edit).unwrap();
        let gpu = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        *host.session = UiSession::new(Renderer(Some(gpu.into())), doc, [256, 192], layer_ui::Platform::Mac).unwrap();
        let svg = export_svg(&mut host);
        assert!(svg.contains("matrix(0.0000004,0,0,1,15,7)"), "{svg}");
        let pix = render_svg(&svg, 256, 192);
        let dark = pix.pixels().iter().filter(|p| p.red() < 128 && p.alpha() > 200).count();
        assert!(dark >= 20, "expected visible stroke pixels in SVG render, got {dark}");
    }
}
