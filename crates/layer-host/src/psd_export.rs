use layer_core::{
    Artwork, Attachment, EffectApplication, EffectInstance, EffectValue, LayerBlend, MaskUse,
    Occurrence, OccurrenceContent, OccurrenceHandle, PortableId, Reach, SceneIndex,
    SceneSnapshot, SceneView, StackHandle, bundled_effect_catalog,
    authored::vector::VectorObject,
    color::{
        ColorProfile, DocumentColor, RgbColor, SampleDepth,
        source::{SourceBuilder, SourceChannels, SourceInterpretation},
    },
    output_support,
};
use layer_psd::{
    BakedLayerPixels, ExportReport, PsdBakeKind, PsdBaker, PsdExportError, PsdExportOptions,
    export_psd_to_writer,
};
#[cfg(not(target_arch = "wasm32"))]
use {
    layer_core::{SceneScope, color::source::SourceImage},
    layer_psd::{PsdBakeRequest, analyze_psd_export},
    layer_render_wgpu::snapshot::SnapshotRenderer,
    layer_ui::ExportRecipe,
};
use std::{
    collections::HashSet,
    io::{Seek, Write},
    sync::Arc,
};

#[cfg(not(target_arch = "wasm32"))]
pub fn write_psd(
    renderer: &mut SnapshotRenderer,
    mut output: impl Write + Seek,
    recipe: &ExportRecipe,
) -> Result<(layer_color::OutputStatistics, ExportReport), String> {
    let scene = renderer.scene().clone();
    let analysis = analyze_psd_export(&scene.artwork).map_err(|e| e.to_string())?;
    let control = renderer.control();
    let mut baker = SnapshotBaker {
        renderer,
        scene: &scene,
    };
    let report = export_psd(&scene.artwork, &analysis, &mut baker, recipe.metadata, control.cancellation_flag(), &mut output)?;
    Ok((Default::default(), report))
}

pub fn export_psd(
    artwork: &Artwork,
    analysis: &layer_psd::PsdExportAnalysis,
    baker: &mut dyn PsdBaker,
    metadata_policy: layer_color::photo::ExportMetadata,
    cancelled: &std::sync::atomic::AtomicBool,
    mut output: impl Write + Seek,
) -> Result<ExportReport, String> {
    let options = PsdExportOptions {
        metadata_policy,
        force_psb: false,
        memory_budget: None,
    };
    export_psd_to_writer(artwork, analysis, baker, &options, cancelled, &mut output).map_err(|error| match error {
        PsdExportError::MemoryBudgetExceeded => layer_ui::DRAWING_MEMORY_EXCEEDED.to_string(),
        other => other.to_string(),
    })
}

#[cfg(not(target_arch = "wasm32"))]
struct SnapshotBaker<'a> {
    renderer: &'a SnapshotRenderer,
    scene: &'a Arc<SceneSnapshot>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SnapshotBaker<'_> {
    fn refusal(&self, reason: String) -> PsdExportError {
        if self.renderer.control().is_cancelled() {
            PsdExportError::Cancelled
        } else {
            PsdExportError::Bake(reason)
        }
    }

    fn bake_kind(&self, kind: &PsdBakeKind) -> Result<BakedLayerPixels, String> {
        let color = self.scene.view().composition().color;
        let depth = psd_depth(color.depth);
        match bake_plan(self.scene, kind)? {
            BakePlan::Empty => empty_transparent_bake(color, depth),
            BakePlan::Render { scene, origin, extent } => Ok(BakedLayerPixels {
                image: self.renderer.render_scoped_source(scene, SceneScope::All, origin, extent, depth)?,
                origin,
            }),
        }
    }
}

pub enum BakePlan {
    Empty,
    Render { scene: Arc<SceneSnapshot>, origin: [i64; 2], extent: [u32; 2] },
}

pub fn bake_plan(scene: &Arc<SceneSnapshot>, kind: &PsdBakeKind) -> Result<BakePlan, String> {
    let canvas_size = scene.view().composition().size;
    match kind {
        PsdBakeKind::SingleLayer { occurrence, canvas_only } => bake_single_layer(scene, *occurrence, None, *canvas_only, canvas_size),
        PsdBakeKind::VectorPart { occurrence, content } => bake_single_layer(scene, *occurrence, Some(content), false, canvas_size),
        PsdBakeKind::LayerWithAttached { owner, attached, bake_mask } => {
            bake_layer_with_attached(scene, *owner, attached, *bake_mask, canvas_size)
        }
        PsdBakeKind::StackPrefix { through, members, force_visible } => {
            bake_stack_prefix(scene, *through, members, *force_visible, canvas_size)
        }
        PsdBakeKind::RawMask { coverage } => bake_raw_mask(scene, *coverage),
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PsdBaker for SnapshotBaker<'_> {
    fn composite(&mut self) -> Result<Arc<SourceImage>, PsdExportError> {
        let comp = self.scene.view().composition();
        self.renderer
            .render_scoped_source(
                self.scene.clone(),
                SceneScope::All,
                [0, 0],
                comp.size,
                psd_depth(comp.color.depth),
            )
            .map_err(|reason| self.refusal(reason))
    }

    fn bake(&mut self, request: &PsdBakeRequest) -> Result<BakedLayerPixels, PsdExportError> {
        self.bake_kind(&request.kind)
            .map_err(|reason| self.refusal(reason))
    }
}

pub fn psd_depth(depth: SampleDepth) -> SampleDepth {
    match depth {
        SampleDepth::U8 => SampleDepth::U8,
        SampleDepth::U16 => SampleDepth::U16,
        SampleDepth::F16 | SampleDepth::F32 => SampleDepth::F32,
    }
}

pub fn empty_transparent_bake(
    doc_color: DocumentColor,
    target_depth: SampleDepth,
) -> Result<BakedLayerPixels, String> {
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: target_depth,
        profile: ColorProfile::Builtin(doc_color.space),
        profile_assumed: false,
    };
    let pixel_bytes = interpretation.pixel_bytes();
    let max_tile_bytes =
        layer_core::raster::TileBlob::max_compressed_len(interpretation.descriptor())
            .ok_or_else(|| "Unsupported baked descriptor".to_string())?;
    let mut builder = SourceBuilder::new([1, 1], interpretation, max_tile_bytes)?;
    builder.push_row(&vec![0u8; pixel_bytes])?;
    Ok(BakedLayerPixels {
        image: Arc::new(builder.finish()?),
        origin: [0, 0],
    })
}

fn collect_reachable(
    artwork: &Artwork,
    stack: StackHandle,
    stacks: &mut HashSet<StackHandle>,
    occurrences: &mut HashSet<OccurrenceHandle>,
) {
    if !stacks.insert(stack) {
        return;
    }
    let Some(s) = artwork.stacks.get(stack) else {
        return;
    };
    for &h in &s.entries {
        if occurrences.insert(h)
            && let Some(occ) = artwork.occurrences.get(h)
            && let OccurrenceContent::Stack(child) = occ.content
        {
            collect_reachable(artwork, child, stacks, occurrences);
        }
    }
}

fn prune_unreachable_attachments(artwork: &mut Artwork) {
    let root_stack = artwork
        .compositions
        .get(artwork.root)
        .map(|c| c.result);
    let Some(root_stack) = root_stack else {
        return;
    };
    let mut kept_stacks = HashSet::new();
    let mut kept_occs = HashSet::new();
    collect_reachable(artwork, root_stack, &mut kept_stacks, &mut kept_occs);
    let all_stacks: Vec<StackHandle> = artwork.stacks.iter().map(|(h, _, _)| h).collect();
    for sh in all_stacks {
        if !kept_stacks.contains(&sh)
            && let Some(s) = artwork.stacks.get_mut(sh)
        {
            s.entries.clear();
        }
    }
    let all_occs: Vec<OccurrenceHandle> = artwork.occurrences.iter().map(|(h, _, _)| h).collect();
    for oh in all_occs {
        if !kept_occs.contains(&oh)
            && let Some(o) = artwork.occurrences.get_mut(oh)
        {
            o.attachment = Attachment::None;
        }
    }
}

fn snapshot_for_temp_artwork(
    base: &SceneSnapshot,
    mut temp_artwork: Artwork,
) -> Result<Arc<SceneSnapshot>, String> {
    prune_unreachable_attachments(&mut temp_artwork);
    let index = Arc::new(SceneIndex::build(&temp_artwork)?);
    let mut snap = SceneSnapshot::new(
        temp_artwork,
        index,
        base.owner,
        base.revision,
        base.context.clone(),
    );
    snap.memory = base.memory.clone();
    #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared scene ownership includes single-threaded Wasm Liquify fields"))]
    let snap = Arc::new(snap);
    Ok(snap)
}

type SupportWindow = ([i64; 2], [u32; 2]);

fn support_window(
    scene: SceneView<'_>,
    canvas_size: [u32; 2],
    include_canvas: bool,
) -> Result<Option<SupportWindow>, String> {
    match output_support(scene, Reach::Content) {
        Ok(mut bounds) => {
            if include_canvas {
                let canvas = layer_core::SupportBounds {
                    min: [0.0, 0.0],
                    max: [f64::from(canvas_size[0]), f64::from(canvas_size[1])],
                };
                bounds = bounds.union(canvas);
            }
            if bounds.is_empty()
                || !bounds.min[0].is_finite()
                || !bounds.min[1].is_finite()
                || !bounds.max[0].is_finite()
                || !bounds.max[1].is_finite()
            {
                return Ok(None);
            }
            let min_x = bounds.min[0].floor() as i64;
            let min_y = bounds.min[1].floor() as i64;
            let max_x = bounds.max[0].ceil() as i64;
            let max_y = bounds.max[1].ceil() as i64;
            let raw_w = max_x
                .checked_sub(min_x)
                .ok_or_else(|| "Baked layer extent overflow".to_string())?;
            let raw_h = max_y
                .checked_sub(min_y)
                .ok_or_else(|| "Baked layer extent overflow".to_string())?;
            if raw_w <= 0 || raw_h <= 0 {
                return Ok(None);
            }
            if raw_w > i64::from(layer_core::MAX_EXTENT)
                || raw_h > i64::from(layer_core::MAX_EXTENT)
                || i32::try_from(min_x).is_err()
                || i32::try_from(min_y).is_err()
                || i32::try_from(max_x).is_err()
                || i32::try_from(max_y).is_err()
            {
                return Err(
                    "Baked layer extent exceeds the maximum supported dimensions".to_string(),
                );
            }
            Ok(Some(([min_x, min_y], [raw_w as u32, raw_h as u32])))
        }
        Err(_) => Ok(Some(([0, 0], canvas_size))),
    }
}

fn bake_single_layer(
    scene: &Arc<SceneSnapshot>,
    occurrence: OccurrenceHandle,
    part: Option<&VectorObject>,
    canvas_only: bool,
    canvas_size: [u32; 2],
) -> Result<BakePlan, String> {
    let world_origin = scene.view().layer_origin(Some(occurrence));
    let mut temp = scene.artwork.clone();
    if let Some(part) = part
        && let Some(OccurrenceContent::Vector(vector)) = temp.occurrences.get(occurrence).map(|o| &o.content)
        && let Some(content) = temp.vectors.get_mut(*vector)
    {
        *content = part.clone();
    }
    let root_stack = temp
        .compositions
        .get(temp.root)
        .ok_or("Missing root composition")?
        .result;
    if let Some(occ) = temp.occurrences.get_mut(occurrence) {
        occ.visible = true;
        occ.opacity = 1.0;
        occ.blend = LayerBlend::Normal;
        occ.attachment = Attachment::None;
        occ.mask = None;
        occ.offset = world_origin;
    }
    if let Some(stack) = temp.stacks.get_mut(root_stack) {
        stack.entries = vec![occurrence];
    }
    let temp_scene = snapshot_for_temp_artwork(scene, temp)?;
    let (origin, extent) = if canvas_only {
        ([0, 0], canvas_size)
    } else {
        match support_window(temp_scene.view(), canvas_size, false)? {
            Some(win) => win,
            None => return Ok(BakePlan::Empty),
        }
    };
    Ok(BakePlan::Render { scene: temp_scene, origin, extent })
}

fn bake_layer_with_attached(
    scene: &Arc<SceneSnapshot>,
    owner: OccurrenceHandle,
    attached: &[OccurrenceHandle],
    bake_mask: bool,
    canvas_size: [u32; 2],
) -> Result<BakePlan, String> {
    let view = scene.view();
    let owner_origin = view.layer_origin(Some(owner));
    let owner_mask_origin = view.mask_origin(owner);
    let mut temp = scene.artwork.clone();
    let root_stack = temp
        .compositions
        .get(temp.root)
        .ok_or("Missing root composition")?
        .result;
    if let Some(occ) = temp.occurrences.get_mut(owner) {
        occ.visible = true;
        occ.opacity = 1.0;
        occ.blend = LayerBlend::Normal;
        occ.attachment = Attachment::None;
        occ.offset = owner_origin;
        if bake_mask {
            if let Some(mask) = occ.mask.as_mut()
                && !mask.linked
                && let Some(origin) = owner_mask_origin
            {
                mask.offset = origin;
            }
        } else {
            occ.mask = None;
        }
    }
    for &ah in attached {
        let ah_origin = view.layer_origin(Some(ah));
        let ah_mask_origin = view.mask_origin(ah);
        if let Some(aocc) = temp.occurrences.get_mut(ah) {
            aocc.offset = ah_origin;
            if let Some(mask) = aocc.mask.as_mut()
                && !mask.linked
                && let Some(origin) = ah_mask_origin
            {
                mask.offset = origin;
            }
        }
    }
    let entries: Vec<OccurrenceHandle> = attached
        .iter()
        .rev()
        .copied()
        .chain(std::iter::once(owner))
        .collect();
    if let Some(stack) = temp.stacks.get_mut(root_stack) {
        stack.entries = entries;
    }
    let temp_scene = snapshot_for_temp_artwork(scene, temp)?;
    let (origin, extent) = match support_window(temp_scene.view(), canvas_size, false)? {
        Some(win) => win,
        None => return Ok(BakePlan::Empty),
    };
    Ok(BakePlan::Render { scene: temp_scene, origin, extent })
}

fn bake_stack_prefix(
    scene: &Arc<SceneSnapshot>,
    through: OccurrenceHandle,
    members: &[OccurrenceHandle],
    force_visible: bool,
    canvas_size: [u32; 2],
) -> Result<BakePlan, String> {
    let view = scene.view();
    let mut isolating_group: Option<OccurrenceHandle> = None;
    let mut cur = view.parent(through);
    while let Some(parent) = cur {
        let Some(pocc) = view.occurrence(parent) else {
            break;
        };
        if !pocc.passes_through() {
            isolating_group = Some(parent);
            break;
        }
        cur = view.parent(parent);
    }

    let mut keep_set: HashSet<OccurrenceHandle> = members.iter().copied().collect();
    for &m in members {
        let mut p = view.parent(m);
        while let Some(parent) = p {
            if Some(parent) == isolating_group {
                break;
            }
            keep_set.insert(parent);
            p = view.parent(parent);
        }
    }

    let mut temp = scene.artwork.clone();
    let root_stack = temp
        .compositions
        .get(temp.root)
        .ok_or("Missing root composition")?
        .result;
    let stack_handles: Vec<StackHandle> = temp.stacks.iter().map(|(h, _, _)| h).collect();
    for sh in stack_handles {
        if let Some(stack) = temp.stacks.get_mut(sh) {
            stack.entries.retain(|h| keep_set.contains(h));
        }
    }
    if let Some(g) = isolating_group {
        let group_origin = view.layer_origin(Some(g));
        if let Some(g_occ) = temp.occurrences.get_mut(g) {
            g_occ.visible = true;
            g_occ.opacity = 1.0;
            g_occ.blend = LayerBlend::Normal;
            g_occ.attachment = Attachment::None;
            g_occ.mask = None;
            g_occ.offset = group_origin;
        }
        if let Some(stack) = temp.stacks.get_mut(root_stack) {
            stack.entries = vec![g];
        }
    }
    if force_visible {
        if let Some(occ) = temp.occurrences.get_mut(through) {
            occ.visible = true;
        }
        let mut p = view.parent(through);
        while let Some(parent) = p {
            if Some(parent) == isolating_group {
                break;
            }
            if let Some(pocc) = temp.occurrences.get_mut(parent) {
                pocc.visible = true;
            }
            p = view.parent(parent);
        }
    }
    let temp_scene = snapshot_for_temp_artwork(scene, temp)?;
    let (origin, extent) = match support_window(temp_scene.view(), canvas_size, true)? {
        Some(win) => win,
        None => return Ok(BakePlan::Empty),
    };
    Ok(BakePlan::Render { scene: temp_scene, origin, extent })
}

fn bake_raw_mask(
    scene: &Arc<SceneSnapshot>,
    coverage: layer_core::CoverageHandle,
) -> Result<BakePlan, String> {
    let doc_color = scene.view().composition().color;
    let cov = scene
        .artwork
        .coverage
        .get(coverage)
        .ok_or("Missing coverage source for mask bake")?
        .clone();
    let domain = cov.domain;
    if domain[0] == 0 || domain[1] == 0 {
        return Ok(BakePlan::Empty);
    }

    let mut temp = Artwork::new(domain).map_err(|e| e.to_string())?;
    if let Some(comp) = temp.compositions.get_mut(temp.root) {
        comp.color = doc_color;
    }
    let cov_handle = temp
        .coverage
        .insert(PortableId::random(), cov)
        .map_err(|e| e.to_string())?;

    let mut fx = EffectInstance::new(
        bundled_effect_catalog()
            .get("solid_color")
            .ok_or("Missing solid_color effect")?
            .program
            .clone(),
    );
    let white = RgbColor::new(doc_color.space, [1.0, 1.0, 1.0, 1.0])?;
    fx.set("color", EffectValue::Color(white))
        .map_err(|e| e.to_string())?;
    let app = EffectApplication::new(fx.program, fx.values, domain);
    let eff_handle = temp
        .effects
        .insert(PortableId::random(), app)
        .map_err(|e| e.to_string())?;
    let mut occ = Occurrence::new(OccurrenceContent::Effect(eff_handle), "Mask");
    occ.mask = Some(MaskUse {
        source: cov_handle,
        enabled: true,
        linked: false,
        inverted: false,
        offset: [0, 0],
    });
    let occ_handle = temp
        .occurrences
        .insert(PortableId::random(), occ)
        .map_err(|e| e.to_string())?;
    let root_stack = temp
        .compositions
        .get(temp.root)
        .ok_or("Missing root composition")?
        .result;
    if let Some(stack) = temp.stacks.get_mut(root_stack) {
        stack.entries = vec![occ_handle];
    }

    let temp_scene = snapshot_for_temp_artwork(scene, temp)?;
    Ok(BakePlan::Render { scene: temp_scene, origin: [0, 0], extent: domain })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn decode_source_rgba_f32(image: &SourceImage) -> Result<Vec<[f32; 4]>, String> {
    let [w, h] = image.extent;
    let width = w as usize;
    let height = h as usize;
    let space = match &image.interpretation.profile {
        ColorProfile::Builtin(s) => *s,
        _ => layer_core::color::RgbSpace::Srgb,
    };
    let channels = match image.interpretation.channels {
        SourceChannels::Rgba => 4usize,
        SourceChannels::Rgb => 3,
        SourceChannels::GrayAlpha => 2,
        SourceChannels::Gray => 1,
        SourceChannels::Cmyk => 4,
    };
    let depth = image.interpretation.depth;
    let bpp = channels * depth.bytes();
    let tile_sz = layer_core::raster::TILE_SIZE as usize;
    let mut out = vec![[0.0f32; 4]; width * height];
    for (&coord, blob) in &image.tiles {
        let raw = blob.decode_on_worker()?;
        let x0 = coord[0].saturating_mul(layer_core::raster::TILE_SIZE) as usize;
        let y0 = coord[1].saturating_mul(layer_core::raster::TILE_SIZE) as usize;
        let tw = width.saturating_sub(x0).min(tile_sz);
        let th = height.saturating_sub(y0).min(tile_sz);
        for ly in 0..th {
            for lx in 0..tw {
                let off = (ly * tile_sz + lx) * bpp;
                let px = match depth {
                    SampleDepth::U8 => {
                        let a = if channels == 4 {
                            f32::from(raw[off + 3]) / 255.0
                        } else {
                            1.0
                        };
                        [
                            space.decode(f64::from(raw[off]) / 255.0) as f32,
                            space.decode(f64::from(raw[off + 1]) / 255.0) as f32,
                            space.decode(f64::from(raw[off + 2]) / 255.0) as f32,
                            a,
                        ]
                    }
                    SampleDepth::U16 => {
                        let read_u16 = |i: usize| {
                            f64::from(u16::from_le_bytes([
                                raw[off + i * 2],
                                raw[off + i * 2 + 1],
                            ])) / 65535.0
                        };
                        let a = if channels == 4 {
                            read_u16(3) as f32
                        } else {
                            1.0
                        };
                        [
                            space.decode(read_u16(0)) as f32,
                            space.decode(read_u16(1)) as f32,
                            space.decode(read_u16(2)) as f32,
                            a,
                        ]
                    }
                    SampleDepth::F16 | SampleDepth::F32 => {
                        let read_f32 = |i: usize| {
                            f32::from_le_bytes([
                                raw[off + i * 4],
                                raw[off + i * 4 + 1],
                                raw[off + i * 4 + 2],
                                raw[off + i * 4 + 3],
                            ])
                        };
                        let a = if channels == 4 { read_f32(3) } else { 1.0 };
                        [read_f32(0), read_f32(1), read_f32(2), a]
                    }
                };
                out[(y0 + ly) * width + (x0 + lx)] = px;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_core::{
        Affine64, BlendSpace, Document, Image, ImageObject, PaintSource,
        authored::vector::{
            Fill, FillRule, ItemId, LiveShape, Paint, PaintEntry, PathItem, Record, ShapeKind,
            Style, VectorObject,
        },
        color::RgbSpace,
        raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TILE_SIZE, TileBlob, TileKey},
    };
    use layer_psd::{ExportChangeKind, PsdImportLimits, import_psd_bytes};
    use layer_render_wgpu::WgpuRasterizer;
    use std::{io::Cursor, sync::atomic::AtomicBool};

    fn solid_paint(extent: [u32; 2], color: DocumentColor, rgba: [u8; 4]) -> PaintSource {
        let desc = color.paint_descriptor();
        let mut buf = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize * 4];
        for y in 0..extent[1] as usize {
            for x in 0..extent[0] as usize {
                let o = (y * TILE_SIZE as usize + x) * 4;
                buf[o..o + 4].copy_from_slice(&rgba);
            }
        }
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
        PaintSource {
            domain: extent,
            raster: RasterRevision::backed(raster),
            base: None,
            operations: Arc::default(),
        }
    }

    fn capture_doc(doc: &Document, rasterizer: &WgpuRasterizer) -> SnapshotRenderer {
        let capture = doc.capture_artwork(Default::default());
        rasterizer
            .snapshot_gpu()
            .capture(capture, Default::default())
            .expect("capture")
    }

    #[test]
    fn gpu_psd_export_bakes_offcanvas_vector_image_and_blur_and_roundtrips_composite() {
        let mut artwork = Artwork::new([32, 32]).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
        let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

        let base_paint = solid_paint([32, 32], doc_color, [40, 80, 180, 255]);
        let base_ph = artwork.paint.insert(PortableId::random(), base_paint).unwrap();
        let base_occ = Occurrence::new(OccurrenceContent::Paint(base_ph), "Background");
        let base_h = artwork
            .occurrences
            .insert(PortableId::random(), base_occ)
            .unwrap();

        let live = LiveShape {
            kind: ShapeKind::Rectangle { radii: [0.0; 4] },
            center: [0.0, 16.0],
            size: [16.0, 12.0],
            rotation: 0.0,
        };
        let geom = Arc::new(live.geometry().unwrap());
        let style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
            paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [0.9, 0.2, 0.1, 1.0]).unwrap()),
            unknown: None,
        })]));
        let mut item = PathItem::new(ItemId(1), geom, style);
        item.fill_rule = FillRule::NonZero;
        item.shape = Some(Arc::new(live));
        let vector = VectorObject::from_records(vec![Record::Path(item)]);
        let vec_h = artwork.vectors.insert(PortableId::random(), vector).unwrap();
        let vec_occ = Occurrence::new(OccurrenceContent::Vector(vec_h), "OffCanvasVector");
        let vec_occ_h = artwork
            .occurrences
            .insert(PortableId::random(), vec_occ)
            .unwrap();

        let interp = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            profile_assumed: false,
        };
        let mut sb =
            SourceBuilder::new([8, 8], interp, (TILE_SIZE * TILE_SIZE) as usize * 4).unwrap();
        let row = [30u8, 220, 60, 255].repeat(8);
        for _ in 0..8 {
            sb.push_row(&row).unwrap();
        }
        let img = Image::from(Arc::new(sb.finish().unwrap()));
        let mut obj = ImageObject::new(img);
        obj.affine = Affine64([1.0, 0.0, 0.0, 1.0, 28.0, 12.0]);
        let obj_h = artwork.objects.insert(PortableId::random(), obj).unwrap();
        let obj_occ = Occurrence::new(OccurrenceContent::Objects(obj_h), "OffCanvasImage");
        let obj_occ_h = artwork
            .occurrences
            .insert(PortableId::random(), obj_occ)
            .unwrap();

        let mut blur = EffectInstance::new(
            bundled_effect_catalog()
                .get("gaussian_blur")
                .expect("gaussian_blur")
                .program
                .clone(),
        );
        blur.set("sigma", EffectValue::Number(2.0)).unwrap();
        let blur_h = artwork
            .effects
            .insert(
                PortableId::random(),
                EffectApplication::new(blur.program, blur.values, [32, 32]),
            )
            .unwrap();
        let blur_occ = Occurrence::new(OccurrenceContent::Effect(blur_h), "BlurAll");
        let blur_occ_h = artwork
            .occurrences
            .insert(PortableId::random(), blur_occ)
            .unwrap();

        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries =
            vec![blur_occ_h, obj_occ_h, vec_occ_h, base_h];

        let doc = Document::from_artwork(artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        let mut renderer = capture_doc(&doc, &rasterizer);
        let orig_pixels = renderer.read_region([0, 0, 32, 32]).unwrap();

        let mut buf = Cursor::new(Vec::new());
        let (_, report) = write_psd(&mut renderer, &mut buf, &ExportRecipe::web_share()).unwrap();
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::VectorAsPixels)
        );
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::ImageObjectAsPixels)
        );
        assert!(
            report
                .items
                .iter()
                .any(|i| matches!(i.kind, ExportChangeKind::FilterMergedWithBelow { .. }))
        );

        let reimported = import_psd_bytes(
            buf.get_ref(),
            "baked.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let re_pixels = re_renderer.read_region([0, 0, 32, 32]).unwrap();

        let mut max_diff = 0.0f32;
        for (a, b) in orig_pixels.iter().zip(&re_pixels) {
            for c in 0..4 {
                max_diff = max_diff.max((a[c] - b[c]).abs());
            }
        }
        assert!(
            max_diff < 0.02,
            "reimported composite diverged from original (max_diff={max_diff})"
        );

        let re_root = reimported
            .document
            .artwork
            .stacks
            .get(reimported.document.composition().result)
            .unwrap();
        let hidden_group_occ = reimported
            .document
            .artwork
            .occurrences
            .get(re_root.entries[1])
            .unwrap();
        assert!(!hidden_group_occ.visible);
        let OccurrenceContent::Stack(hidden_stack) = hidden_group_occ.content else {
            panic!("expected hidden original group");
        };
        let hidden_children = &reimported
            .document
            .artwork
            .stacks
            .get(hidden_stack)
            .unwrap()
            .entries;
        let vec_re = hidden_children
            .iter()
            .filter_map(|&h| reimported.document.artwork.occurrences.get(h))
            .find(|o| o.name.as_ref() == "OffCanvasVector")
            .expect("OffCanvasVector in hidden group");
        assert!(
            vec_re.offset[0] < 0,
            "off-canvas vector negative X should survive export, got {:?}",
            vec_re.offset
        );
        let img_re = hidden_children
            .iter()
            .filter_map(|&h| reimported.document.artwork.occurrences.get(h))
            .find(|o| o.name.as_ref() == "OffCanvasImage")
            .expect("OffCanvasImage in hidden group");
        let OccurrenceContent::Paint(img_ph) = img_re.content else {
            panic!("expected baked paint for image object");
        };
        let img_paint = reimported.document.artwork.paint.get(img_ph).unwrap();
        assert!(
            img_re.offset[0] + i64::from(img_paint.domain[0]) > 32,
            "off-canvas image right edge > 32 should survive export, offset={:?} domain={:?}",
            img_re.offset,
            img_paint.domain
        );
    }

    #[test]
    fn gpu_psd_export_f16_hdr_promotes_to_32bit_and_preserves_values_above_one() {
        let mut artwork = Artwork::new([8, 8]).unwrap();
        let hdr_color = DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::F16,
        };
        {
            let comp = artwork.compositions.get_mut(artwork.root).unwrap();
            comp.color = hdr_color;
            comp.blend = BlendSpace::Linear;
        }
        let desc = hdr_color.paint_descriptor();
        let mut buf = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize * 8];
        let r_bits = layer_core::color::f16::from_f32(3.5);
        let g_bits = layer_core::color::f16::from_f32(0.5);
        let b_bits = layer_core::color::f16::from_f32(0.25);
        let a_bits = layer_core::color::f16::from_f32(1.0);
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * TILE_SIZE as usize + x) * 8;
                buf[o..o + 2].copy_from_slice(&r_bits.to_le_bytes());
                buf[o + 2..o + 4].copy_from_slice(&g_bits.to_le_bytes());
                buf[o + 4..o + 6].copy_from_slice(&b_bits.to_le_bytes());
                buf[o + 6..o + 8].copy_from_slice(&a_bits.to_le_bytes());
            }
        }
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
        let paint = PaintSource {
            domain: [8, 8],
            raster: RasterRevision::backed(raster),
            base: None,
            operations: Arc::default(),
        };
        let ph = artwork.paint.insert(PortableId::random(), paint).unwrap();
        let occ = Occurrence::new(OccurrenceContent::Paint(ph), "BrightHdr");
        let oh = artwork.occurrences.insert(PortableId::random(), occ).unwrap();
        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![oh];

        let doc = Document::from_artwork(artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(hdr_color).unwrap();
        let mut renderer = capture_doc(&doc, &rasterizer);
        let mut out = Cursor::new(Vec::new());
        let (_, report) = write_psd(&mut renderer, &mut out, &ExportRecipe::web_share()).unwrap();
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::Float16PromotedTo32)
        );

        let reimported = import_psd_bytes(
            out.get_ref(),
            "hdr.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(reimported.document.composition().color.depth, SampleDepth::F32);
        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let px = re_renderer.read_region([0, 0, 1, 1]).unwrap()[0];
        assert!(
            (px[0] - 3.5).abs() < 0.05 && (px[1] - 0.5).abs() < 0.02,
            "expected HDR red ~3.5, got {px:?}"
        );
    }

    #[test]
    fn gpu_psd_export_b1_filter_inside_isolated_group_succeeds_and_matches_composite() {
        let mut artwork = Artwork::new([32, 32]).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
        let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

        let bg_ph = artwork
            .paint
            .insert(
                PortableId::random(),
                solid_paint([32, 32], doc_color, [20, 40, 80, 255]),
            )
            .unwrap();
        let bg_h = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(bg_ph), "Bg"),
            )
            .unwrap();

        let stripe_ph = artwork
            .paint
            .insert(
                PortableId::random(),
                solid_paint([12, 12], doc_color, [240, 80, 30, 255]),
            )
            .unwrap();
        let mut stripe_occ = Occurrence::new(OccurrenceContent::Paint(stripe_ph), "Patch");
        stripe_occ.offset = [10, 10];
        let stripe_h = artwork
            .occurrences
            .insert(PortableId::random(), stripe_occ)
            .unwrap();

        let mut blur = EffectInstance::new(
            bundled_effect_catalog()
                .get("gaussian_blur")
                .unwrap()
                .program
                .clone(),
        );
        blur.set("sigma", EffectValue::Number(2.0)).unwrap();
        let blur_eh = artwork
            .effects
            .insert(
                PortableId::random(),
                EffectApplication::new(blur.program, blur.values, [32, 32]),
            )
            .unwrap();
        let blur_h = artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Effect(blur_eh), "InnerBlur"),
            )
            .unwrap();

        let grp_stack = artwork
            .stacks
            .insert(
                PortableId::random(),
                layer_core::Stack {
                    entries: vec![blur_h, stripe_h],
                },
            )
            .unwrap();
        let mut grp_occ = Occurrence::new(OccurrenceContent::Stack(grp_stack), "Isolated");
        grp_occ.blend = LayerBlend::Normal;
        let grp_h = artwork
            .occurrences
            .insert(PortableId::random(), grp_occ)
            .unwrap();

        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![grp_h, bg_h];

        let doc = Document::from_artwork(artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        let mut orig_renderer = capture_doc(&doc, &rasterizer);
        let orig_pixels = orig_renderer.read_region([0, 0, 32, 32]).unwrap();

        let mut out = Cursor::new(Vec::new());
        let (_, report) = write_psd(&mut orig_renderer, &mut out, &ExportRecipe::web_share()).unwrap();
        assert!(
            report
                .items
                .iter()
                .any(|i| matches!(i.kind, ExportChangeKind::FilterMergedWithBelow { .. }))
        );

        let reimported = import_psd_bytes(
            out.get_ref(),
            "isolated_blur.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let re_pixels = re_renderer.read_region([0, 0, 32, 32]).unwrap();
        let max_diff = orig_pixels
            .iter()
            .zip(re_pixels.iter())
            .flat_map(|(a, b)| [0, 1, 2, 3].map(|c| (a[c] - b[c]).abs()))
            .fold(0.0f32, f32::max);
        assert!(max_diff < 0.03, "isolated group blur diff {max_diff}");
    }

    #[test]
    fn gpu_psd_export_b2_moved_group_children_bake_and_reopen_at_world_origin() {
        let mut artwork = Artwork::new([32, 32]).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
        let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

        let live = LiveShape {
            kind: ShapeKind::Rectangle { radii: [0.0; 4] },
            center: [4.0, 4.0],
            size: [8.0, 8.0],
            rotation: 0.0,
        };
        let geom = Arc::new(live.geometry().unwrap());
        let style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill {
            paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [0.9, 0.1, 0.2, 1.0]).unwrap()),
            unknown: None,
        })]));
        let mut item = PathItem::new(ItemId(1), geom, style);
        item.fill_rule = FillRule::NonZero;
        item.shape = Some(Arc::new(live));
        let vec_h = artwork
            .vectors
            .insert(
                PortableId::random(),
                VectorObject::from_records(vec![Record::Path(item)]),
            )
            .unwrap();
        let mut vec_occ = Occurrence::new(OccurrenceContent::Vector(vec_h), "MovedVec");
        vec_occ.offset = [2, 3];
        let vec_occ_h = artwork
            .occurrences
            .insert(PortableId::random(), vec_occ)
            .unwrap();

        let grp_stack = artwork
            .stacks
            .insert(
                PortableId::random(),
                layer_core::Stack {
                    entries: vec![vec_occ_h],
                },
            )
            .unwrap();
        let mut grp_occ = Occurrence::new(OccurrenceContent::Stack(grp_stack), "ShiftedGroup");
        grp_occ.offset = [10, 12];
        let grp_h = artwork
            .occurrences
            .insert(PortableId::random(), grp_occ)
            .unwrap();

        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![grp_h];

        let doc = Document::from_artwork(artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        let mut orig_renderer = capture_doc(&doc, &rasterizer);
        let orig_pixels = orig_renderer.read_region([0, 0, 32, 32]).unwrap();

        let mut out = Cursor::new(Vec::new());
        write_psd(&mut orig_renderer, &mut out, &ExportRecipe::web_share()).unwrap();

        let reimported = import_psd_bytes(
            out.get_ref(),
            "moved_vec.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let re_pixels = re_renderer.read_region([0, 0, 32, 32]).unwrap();
        let max_diff = orig_pixels
            .iter()
            .zip(re_pixels.iter())
            .flat_map(|(a, b)| [0, 1, 2, 3].map(|c| (a[c] - b[c]).abs()))
            .fold(0.0f32, f32::max);
        assert!(max_diff < 0.02, "moved group vector diff {max_diff}");
        assert!(re_pixels[18 * 32 + 16][0] > 0.7);
        assert!(re_pixels[4 * 32 + 4][3] < 0.05);
    }

    #[test]
    fn gpu_psd_export_b3_attached_filter_on_masked_layer_blurs_mask_edge_once() {
        let mut artwork = Artwork::new([32, 32]).unwrap();
        artwork.compositions.get_mut(artwork.root).unwrap().blend = BlendSpace::Perceptual;
        let doc_color = artwork.compositions.get(artwork.root).unwrap().color;

        let ph = artwork
            .paint
            .insert(
                PortableId::random(),
                solid_paint([32, 32], doc_color, [255, 60, 40, 255]),
            )
            .unwrap();
        let mask_desc = doc_color.coverage_descriptor();
        let mut mask_buf = vec![0u8; (TILE_SIZE * TILE_SIZE) as usize];
        for y in 8..24usize {
            for x in 8..24usize {
                mask_buf[y * TILE_SIZE as usize + x] = 255;
            }
        }
        let mut mask_raster = RasterData::default();
        mask_raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Mask,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(mask_desc, &mask_buf).unwrap()),
        );
        let cov_h = artwork
            .coverage
            .insert(
                PortableId::random(),
                layer_core::CoverageSource {
                    domain: [32, 32],
                    default_coverage: 0.0,
                    raster: RasterRevision::backed(mask_raster),
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let mut occ = Occurrence::new(OccurrenceContent::Paint(ph), "MaskedOwner");
        occ.mask = Some(MaskUse {
            source: cov_h,
            enabled: true,
            linked: true,
            inverted: false,
            offset: [0, 0],
        });
        let owner_h = artwork
            .occurrences
            .insert(PortableId::random(), occ)
            .unwrap();

        let mut blur = EffectInstance::new(
            bundled_effect_catalog()
                .get("gaussian_blur")
                .unwrap()
                .program
                .clone(),
        );
        blur.set("sigma", EffectValue::Number(3.0)).unwrap();
        let blur_eh = artwork
            .effects
            .insert(
                PortableId::random(),
                EffectApplication::new(blur.program, blur.values, [32, 32]),
            )
            .unwrap();
        let mut blur_occ = Occurrence::new(OccurrenceContent::Effect(blur_eh), "AttachedBlur");
        blur_occ.attachment = Attachment::Effect;
        let blur_h = artwork
            .occurrences
            .insert(PortableId::random(), blur_occ)
            .unwrap();

        let root_stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(root_stack).unwrap().entries = vec![blur_h, owner_h];

        let doc = Document::from_artwork(artwork).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        let mut orig_renderer = capture_doc(&doc, &rasterizer);
        let orig_pixels = orig_renderer.read_region([0, 0, 32, 32]).unwrap();

        let mut out = Cursor::new(Vec::new());
        let (_, report) = write_psd(&mut orig_renderer, &mut out, &ExportRecipe::web_share()).unwrap();
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::LayerMaskMerged)
        );

        let reimported = import_psd_bytes(
            out.get_ref(),
            "masked_attached_blur.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let re_owner = reimported
            .document
            .artwork
            .occurrences
            .iter()
            .find(|(_, _, o)| o.name.as_ref() == "MaskedOwner")
            .unwrap()
            .2;
        assert!(re_owner.mask.is_none());

        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let re_pixels = re_renderer.read_region([0, 0, 32, 32]).unwrap();
        let max_diff = orig_pixels
            .iter()
            .zip(re_pixels.iter())
            .flat_map(|(a, b)| [0, 1, 2, 3].map(|c| (a[c] - b[c]).abs()))
            .fold(0.0f32, f32::max);
        assert!(max_diff < 0.03, "masked attached blur diff {max_diff}");
        assert!(
            re_pixels[16 * 32 + 6][3] > 0.05,
            "blur halo outside mask should remain visible, got {:?}",
            re_pixels[16 * 32 + 6]
        );
    }

    #[test]
    fn gpu_psd_export_b4_lit_paper_relief_preserved_under_opaque_paint() {
        let mut doc = Document::new(
            PortableId::random(),
            64,
            64,
            layer_core::DocumentNames {
                paint: "Paint".into(),
                paper: "Paper".into(),
            },
        );
        doc.artwork
            .compositions
            .get_mut(doc.artwork.root)
            .unwrap()
            .blend = BlendSpace::Perceptual;
        let doc_color = doc.composition().color;

        let rough = layer_core::paper::built_in_paper("rough")
            .unwrap()
            .texture
            .clone();
        let paper_occ = doc.bottom_paper().unwrap();
        let paper_eh = doc.scene().effect_handle(paper_occ).unwrap();
        {
            let app = doc.artwork.effects.get_mut(paper_eh).unwrap();
            let mut inst = EffectInstance {
                program: app.program.clone(),
                values: app.values.clone(),
            };
            inst.set("texture", EffectValue::Texture(rough)).unwrap();
            inst.set(layer_core::paper::RELIEF, EffectValue::Number(150.0))
                .unwrap();
            inst.set(layer_core::paper::THROUGH_PAINT, EffectValue::Number(100.0))
                .unwrap();
            app.values = inst.values;
        }

        let paint_occ = doc.working.occurrence.unwrap();
        let OccurrenceContent::Paint(paint_h) = doc.artwork.occurrences.get(paint_occ).unwrap().content
        else {
            panic!("expected paint");
        };
        *doc.artwork.paint.get_mut(paint_h).unwrap() =
            solid_paint([64, 64], doc_color, [130, 130, 130, 255]);

        let rasterizer = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        let mut orig_renderer = capture_doc(&doc, &rasterizer);
        let orig_pixels = orig_renderer.read_region([0, 0, 64, 64]).unwrap();
        let min_luma = orig_pixels.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let max_luma = orig_pixels.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        assert!(
            max_luma - min_luma > 0.02,
            "paper relief must visibly shade opaque paint, range {min_luma}..{max_luma}"
        );

        let mut out = Cursor::new(Vec::new());
        let (_, report) = write_psd(&mut orig_renderer, &mut out, &ExportRecipe::web_share()).unwrap();
        assert!(
            report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::PaperReliefMerged)
        );
        assert!(
            !report
                .items
                .iter()
                .any(|i| i.kind == ExportChangeKind::PaperAsPixels)
        );

        let reimported = import_psd_bytes(
            out.get_ref(),
            "lit_paper.psd",
            &PsdImportLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
        let mut re_renderer = capture_doc(&reimported.document, &rasterizer);
        let re_pixels = re_renderer.read_region([0, 0, 64, 64]).unwrap();
        let max_diff = orig_pixels
            .iter()
            .zip(re_pixels.iter())
            .flat_map(|(a, b)| [0, 1, 2, 3].map(|c| (a[c] - b[c]).abs()))
            .fold(0.0f32, f32::max);
        assert!(max_diff < 0.02, "lit paper relief export diff {max_diff}");
    }

    #[test]
    fn gpu_psd_export_sf10_and_sf12b_noisy_tile_and_tiny_float_alpha_preserve_pixels() {
        let mut noisy_art = Artwork::new([256, 256]).unwrap();
        let u8_color = DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::U8,
        };
        let desc = u8_color.paint_descriptor();
        let mut noisy_buf = vec![0u8; desc.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for byte in &mut noisy_buf {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            *byte = (seed >> 56) as u8;
        }
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(desc, &noisy_buf).unwrap()),
        );
        let ph = noisy_art
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: [256, 256],
                    raster: RasterRevision::backed(raster),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let oh = noisy_art
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(ph), "Noisy"),
            )
            .unwrap();
        let root = noisy_art.compositions.get(noisy_art.root).unwrap().result;
        noisy_art.stacks.get_mut(root).unwrap().entries = vec![oh];
        let noisy_doc = Document::from_artwork(noisy_art).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(u8_color).unwrap();
        let mut renderer = capture_doc(&noisy_doc, &rasterizer);
        let mut out = Cursor::new(Vec::new());
        write_psd(&mut renderer, &mut out, &ExportRecipe::web_share()).unwrap();

        let mut f32_art = Artwork::new([8, 8]).unwrap();
        let f32_color = DocumentColor {
            space: RgbSpace::Srgb,
            depth: SampleDepth::F32,
        };
        {
            let comp = f32_art.compositions.get_mut(f32_art.root).unwrap();
            comp.color = f32_color;
            comp.blend = BlendSpace::Linear;
        }
        let f32_desc = f32_color.paint_descriptor();
        let mut f32_buf = vec![0u8; f32_desc.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()];
        let alpha = 1e-7f32;
        let straight_r = 0.8f32;
        for y in 0..8usize {
            for x in 0..8usize {
                let o = (y * TILE_SIZE as usize + x) * 16;
                f32_buf[o..o + 4].copy_from_slice(&straight_r.to_le_bytes());
                f32_buf[o + 12..o + 16].copy_from_slice(&alpha.to_le_bytes());
            }
        }
        let mut f32_raster = RasterData::default();
        f32_raster.tiles.insert(
            TileKey {
                plane: RasterPlane::Color,
                coordinate: [0, 0],
            },
            RasterTile::backed(TileBlob::encode(f32_desc, &f32_buf).unwrap()),
        );
        let f32_ph = f32_art
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: [8, 8],
                    raster: RasterRevision::backed(f32_raster),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let f32_oh = f32_art
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(f32_ph), "TinyAlpha"),
            )
            .unwrap();
        let f32_root = f32_art.compositions.get(f32_art.root).unwrap().result;
        f32_art.stacks.get_mut(f32_root).unwrap().entries = vec![f32_oh];
        let f32_doc = Document::from_artwork(f32_art).unwrap();
        let f32_rasterizer = WgpuRasterizer::new_native_headless(f32_color).unwrap();
        let f32_renderer = capture_doc(&f32_doc, &f32_rasterizer);
        let baked = f32_renderer
            .render_scoped_source(
                f32_renderer.scene().clone(),
                SceneScope::All,
                [0, 0],
                [8, 8],
                SampleDepth::F32,
            )
            .unwrap();
        let decoded = baked.tiles.get(&[0, 0]).unwrap().decode_on_worker().unwrap();
        let r = f32::from_le_bytes([decoded[0], decoded[1], decoded[2], decoded[3]]);
        let a = f32::from_le_bytes([decoded[12], decoded[13], decoded[14], decoded[15]]);
        assert!(
            a > 0.0 && (r - straight_r).abs() < 0.05,
            "expected unpremultiplied red ~{straight_r} at tiny alpha {a}, got r={r}"
        );
    }

    #[test]
    fn toned_folder_psd_export_has_the_dots() {
        let mut art = Artwork::new([128, 128]).unwrap();
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        art.compositions.get_mut(art.root).unwrap().color = color;
        let desc = color.paint_descriptor();
        let mut buf = vec![0u8; desc.byte_len([TILE_SIZE, TILE_SIZE]).unwrap()];
        for y in 0..128usize {
            for x in 0..128usize {
                let o = (y * TILE_SIZE as usize + x) * 4;
                buf[o..o + 4].copy_from_slice(&[179, 179, 179, 255]);
            }
        }
        let mut raster = RasterData::default();
        raster.tiles.insert(
            TileKey { plane: RasterPlane::Color, coordinate: [0, 0] },
            RasterTile::backed(TileBlob::encode(desc, &buf).unwrap()),
        );
        let paint_h = art.paint.insert(PortableId::random(), PaintSource {
            domain: [128, 128], raster: RasterRevision::backed(raster), base: None, operations: Arc::default(),
        }).unwrap();
        let child_occ = art.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Paint(paint_h), "Gray")).unwrap();
        let folder_stack = art.stacks.insert(PortableId::random(), layer_core::Stack { entries: vec![child_occ] }).unwrap();
        let folder_occ = art.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Stack(folder_stack), "Tones")).unwrap();

        let mut fx = EffectInstance::new(bundled_effect_catalog().get("screentone").unwrap().program());
        fx.set_choice("shape", "dots").unwrap();
        fx.set("size", EffectValue::Number(10.0)).unwrap();
        fx.set("angle", EffectValue::Number(45.0)).unwrap();
        fx.set("density", EffectValue::Number(100.0)).unwrap();
        fx.set("ink", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [0., 0., 0., 1.]).unwrap())).unwrap();
        fx.set("paper", EffectValue::Color(RgbColor::new(RgbSpace::Srgb, [1., 1., 1., 1.]).unwrap())).unwrap();
        fx.set("clear_paper", EffectValue::Toggle(false)).unwrap();
        let eff_h = art.effects.insert(PortableId::random(), EffectApplication::new(fx.program, fx.values, [128, 128])).unwrap();
        let mut fx_occ = Occurrence::new(OccurrenceContent::Effect(eff_h), "Screentone");
        fx_occ.attachment = Attachment::Effect;
        let fx_occ_h = art.occurrences.insert(PortableId::random(), fx_occ).unwrap();

        let root = art.compositions.get(art.root).unwrap().result;
        art.stacks.get_mut(root).unwrap().entries = vec![fx_occ_h, folder_occ];
        let doc = Document::from_artwork(art).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = capture_doc(&doc, &rasterizer);
        let mut out = Cursor::new(Vec::new());
        write_psd(&mut renderer, &mut out, &ExportRecipe::web_share()).unwrap();

        let cancel = std::sync::atomic::AtomicBool::new(false);
        let imported = layer_psd::import_psd_bytes(&out.into_inner(), "toned-folder.psd", &layer_psd::PsdImportLimits::default(), &cancel).unwrap();
        assert!(imported.document.artwork.effects.is_empty());
        let mut re_renderer = capture_doc(&imported.document, &rasterizer);
        let px = re_renderer.read_region([0, 0, 128, 128]).unwrap();
        let (mut ink, mut paper, mut total) = (0usize, 0usize, 0usize);
        for p in px {
            total += 1;
            if p[0] < 0.01 && p[3] > 0.99 { ink += 1; }
            else if p[0] > 0.99 && p[3] > 0.99 { paper += 1; }
            else { panic!("expected hard dot or paper pixel in exported PSD, got {p:?}"); }
        }
        let share = ink as f64 / total as f64;
        assert!((share - 0.30).abs() <= 0.02 && ink + paper == total, "exported PSD ink share={share:.4} paper={paper}");
    }

    #[test]
    fn psd_export_bakes_vector_layer_with_outer_transform() {
        use layer_core::authored::{Affine64, vector::{Anchor, Fill, ItemId, Paint, PaintEntry, PathGeometry, PathItem, Record, Style, Subpath, VectorObject}};
        let mut art = Artwork::new([128, 128]).unwrap();
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        art.compositions.get_mut(art.root).unwrap().color = color;
        let square = PathItem::new(
            ItemId(1),
            Arc::new(PathGeometry::new(vec![Subpath::new(&[[10., 10.], [30., 10.], [30., 30.], [10., 30.]].map(Anchor::corner), true)]).unwrap()),
            Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(RgbColor::new(RgbSpace::Srgb, [0.9, 0.2, 0.1, 1.0]).unwrap()), unknown: None })])),
        );
        let w = Affine64([0., 1., -2., 0., 110., 15.]);
        let vh = art.vectors.insert(PortableId::random(), VectorObject::from_records(vec![Record::Path(square)]).with_transform(w).unwrap()).unwrap();
        let occ = art.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Vector(vh), "TransformedVec")).unwrap();
        let root = art.compositions.get(art.root).unwrap().result;
        art.stacks.get_mut(root).unwrap().entries = vec![occ];
        let doc = Document::from_artwork(art).unwrap();
        let rasterizer = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut renderer = capture_doc(&doc, &rasterizer);
        let live = renderer.read_region([0, 0, 128, 128]).unwrap();
        let mut out = Cursor::new(Vec::new());
        write_psd(&mut renderer, &mut out, &ExportRecipe::web_share()).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let imported = layer_psd::import_psd_bytes(&out.into_inner(), "transformed-vec.psd", &layer_psd::PsdImportLimits::default(), &cancel).unwrap();
        let mut re_renderer = capture_doc(&imported.document, &rasterizer);
        let baked = re_renderer.read_region([0, 0, 128, 128]).unwrap();
        let max_diff = live.iter().zip(&baked).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0f32, f32::max);
        assert!(max_diff < 0.02, "PSD export of outer-W vector layer diverged by {max_diff}");
        let mapped = w.map([20., 20.]);
        let p = baked[mapped[1].round() as usize * 128 + mapped[0].round() as usize];
        assert!(p[0] > 0.7 && p[3] > 0.9, "expected red pixel at mapped center {mapped:?}, got {p:?}");
    }
}
