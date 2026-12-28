use crate::{
    adjustments::{ExportCloseMatch, ExportEffectClassification, classify_export_effect},
    text::export::{SplitVector, TypeLayer, VectorPart, has_text, split_vector},
};
use layer_core::{
    Artwork, BlendSpace, CoverageHandle, OccurrenceContent, OccurrenceHandle, PortableId, Reach,
    RulerGeometry, SceneIndex, SceneView, StackHandle,
    authored::vector::VectorObject,
    color::SampleDepth,
    output_support,
    raster::{RasterPlane, TILE_SIZE},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};
use thiserror::Error;

pub const PSD_MAX_DIMENSION: u32 = 30_000;
pub const PSD_MAX_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const PSD_SAVE_HEADROOM: u64 = 1024 * 1024;
pub const PSD_ESTIMATE_THRESHOLD: u64 = PSD_MAX_FILE_BYTES - PSD_SAVE_HEADROOM;
pub const PSD_MAX_EXTRA_CHANNELS: usize = 52;

#[derive(Debug, Error)]
pub enum PsdExportError {
    #[error("invalid artwork for PSD export: {0}")]
    InvalidArtwork(String),
    #[error("missing baked pixels for PSD export")]
    MissingBake,
    #[error("{0}")]
    Bake(String),
    #[error("PSD export cancelled")]
    Cancelled,
    #[error("memory budget exceeded during PSD export")]
    MemoryBudgetExceeded,
    #[error("PSD file exceeds 2 GiB limit; export as PSB instead")]
    ExceedsPsdLimit,
    #[error("PSD color profile error: {0}")]
    ColorProfile(String),
    #[error("PSD metadata error: {0}")]
    Metadata(String),
    #[error("PSD encoding error: {0}")]
    Encode(#[from] psd_format::PsdError),
    #[error("I/O error writing PSD: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportTextLoss {
    Readings,
    EmphasisMarks,
    MovedLetters,
    VerticalSettings,
    LineRules,
    FontAxes,
    Overline,
    Gradients,
    Outlines,
    Bend,
    Perspective,
    PathSide,
    BalloonShape,
    BoxAlign,
    Crop,
    Filters,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExportChangeKind {
    WetPaintDry,
    VectorAsPixels,
    TextAsPixels,
    TextLosesWhenEdited { settings: Vec<ExportTextLoss> },
    ImageObjectAsPixels,
    PaperAsPixels,
    PaperReliefMerged,
    LayerMaskMerged,
    MaskInversionBaked,
    LayerColorModeToRgb,
    NonOrthogonalGuidesDropped { dropped: usize },
    SymmetryGuidesDropped { dropped: usize },
    PerspectiveGuidesDropped { dropped: usize },
    GeneratorAsPixels { effect_id: String, effect_name: String },
    FilterMergedIntoLayer { effect_id: String, effect_name: String },
    FilterMergedWithBelow { effect_id: String, effect_name: String },
    CloseMatchCurves,
    CloseMatchHueSaturation,
    CloseMatchBrightnessContrast,
    CloseMatchPosterize,
    CloseMatchThreshold,
    Float16PromotedTo32,
    LinearBlendSpace,
    LargeDocumentPsb,
    AlphaChannelLimitDropped {
        dropped: usize,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        dropped_ids: Vec<PortableId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ExportChangeItem {
    pub kind: ExportChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_id: Option<PortableId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportReport {
    #[serde(default)]
    pub items: Vec<ExportChangeItem>,
    #[serde(default)]
    pub use_psb: bool,
    #[serde(default)]
    pub estimated_bytes: u64,
}

impl ExportReport {
    pub fn is_clean(&self) -> bool {
        self.items.is_empty()
    }

    pub fn extension(&self) -> &'static str {
        if self.use_psb { "psb" } else { "psd" }
    }

    pub fn new_losses_since<'a>(&'a self, previous: &ExportReport) -> Vec<&'a ExportChangeItem> {
        let prior: BTreeSet<(&ExportChangeKind, Option<PortableId>)> = previous
            .items
            .iter()
            .map(|item| (&item.kind, item.layer_id))
            .collect();
        self.items
            .iter()
            .filter(|item| !prior.contains(&(&item.kind, item.layer_id)))
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PsdBakeKey {
    Composite,
    Layer(OccurrenceHandle),
    VectorPart(OccurrenceHandle, u32),
    AttachedStack(OccurrenceHandle),
    PrefixThrough(OccurrenceHandle),
    Mask(CoverageHandle),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PsdBakeKind {
    SingleLayer {
        occurrence: OccurrenceHandle,
        canvas_only: bool,
    },
    VectorPart {
        occurrence: OccurrenceHandle,
        content: VectorObject,
    },
    LayerWithAttached {
        owner: OccurrenceHandle,
        attached: Vec<OccurrenceHandle>,
        bake_mask: bool,
    },
    StackPrefix {
        through: OccurrenceHandle,
        members: Vec<OccurrenceHandle>,
        force_visible: bool,
    },
    RawMask {
        coverage: CoverageHandle,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct PsdBakeRequest {
    pub key: PsdBakeKey,
    pub kind: PsdBakeKind,
}

#[derive(Clone, Debug)]
pub enum PsdNode {
    DirectPaint {
        occurrence: OccurrenceHandle,
        clipping: bool,
        isolated_inner: bool,
    },
    BakedLayer {
        occurrence: OccurrenceHandle,
        bake_key: PsdBakeKey,
        clipping: bool,
        isolated_inner: bool,
        mask_merged: bool,
        type_layer: Option<Arc<TypeLayer>>,
    },
    VectorGroup {
        occurrence: OccurrenceHandle,
        parts: Vec<PsdVectorPart>,
        clipping: bool,
        isolated_inner: bool,
    },
    Adjustment {
        occurrence: OccurrenceHandle,
        clipping: bool,
    },
    SolidFill {
        occurrence: OccurrenceHandle,
        clipping: bool,
    },
    GradientFill {
        occurrence: OccurrenceHandle,
        bake_key: PsdBakeKey,
        clipping: bool,
    },
    Group {
        occurrence: OccurrenceHandle,
        children: Vec<PsdNode>,
        clipping: bool,
        isolated_inner: bool,
    },
    AttachedGroup {
        owner: OccurrenceHandle,
        children: Vec<PsdNode>,
        clipping: bool,
    },
    MergedFilterResult {
        occurrence: OccurrenceHandle,
        bake_key: PsdBakeKey,
        visible: bool,
    },
    OriginalGroup {
        name: String,
        children: Vec<PsdNode>,
        visible: bool,
    },
}

#[derive(Clone, Debug)]
pub enum PsdVectorPart {
    Layer {
        bake_key: PsdBakeKey,
        type_layer: Option<Arc<TypeLayer>>,
    },
    Group {
        name: Option<Arc<str>>,
        opacity: f64,
        visible: bool,
        parts: Vec<PsdVectorPart>,
    },
}

#[derive(Clone, Debug)]
pub struct PsdExportAnalysis {
    pub report: ExportReport,
    pub bakes: Vec<PsdBakeRequest>,
    pub(crate) nodes: Vec<PsdNode>,
    pub(crate) selections: Vec<OccurrenceHandle>,
}

pub fn analyze_psd_export(artwork: &Artwork) -> Result<PsdExportAnalysis, PsdExportError> {
    let index = std::sync::Arc::new(
        SceneIndex::build(artwork).map_err(PsdExportError::InvalidArtwork)?,
    );
    let scene = SceneView::new(artwork, &index);
    let comp = scene.composition();
    let doc_space = comp.color.space;
    let doc_depth = comp.color.depth;
    let canvas_size = comp.size;
    let depth_bytes: u64 = match doc_depth {
        SampleDepth::U8 => 1,
        SampleDepth::U16 => 2,
        SampleDepth::F16 | SampleDepth::F32 => 4,
    };

    let lit_paper_occ = layer_core::paper::lit_paper(scene).and_then(|(paper, light)| {
        let lights_above = has_visible_artwork_above(scene, paper)
            && (light.through_paint > 0.0 || !layer_core::paper::separates(scene, paper));
        lights_above.then_some(paper)
    });

    let mut state = Analyzer {
        artwork,
        scene,
        doc_space,
        doc_depth,
        canvas_size,
        depth_bytes,
        lit_paper_occ,
        items: Vec::new(),
        bakes: Vec::new(),
        baked_keys: BTreeSet::new(),
        estimated_bytes: 0,
        requires_psb: false,
        selections: Vec::new(),
    };

    let canvas_pixels = u64::from(canvas_size[0]).saturating_mul(u64::from(canvas_size[1]));
    state.account_rect_bytes(
        u64::from(canvas_size[0]),
        u64::from(canvas_size[1]),
        canvas_pixels,
        4,
    )?;

    if doc_depth == SampleDepth::F16 {
        state.items.push(ExportChangeItem {
            kind: ExportChangeKind::Float16PromotedTo32,
            layer_id: None,
            layer_name: None,
        });
    }
    if matches!(doc_depth, SampleDepth::U8 | SampleDepth::U16) && comp.blend == BlendSpace::Linear {
        state.items.push(ExportChangeItem {
            kind: ExportChangeKind::LinearBlendSpace,
            layer_id: None,
            layer_name: None,
        });
    }

    let (symmetry, perspective, angled) = count_dropped_guides(artwork);
    for (dropped, kind) in [
        (angled, ExportChangeKind::NonOrthogonalGuidesDropped { dropped: angled }),
        (symmetry, ExportChangeKind::SymmetryGuidesDropped { dropped: symmetry }),
        (perspective, ExportChangeKind::PerspectiveGuidesDropped { dropped: perspective }),
    ] {
        if dropped > 0 {
            state.items.push(ExportChangeItem { kind, layer_id: None, layer_name: None });
        }
    }

    let mut nodes = state.analyze_stack(comp.result, Vec::new())?;

    if let Some(paper) = lit_paper_occ
        && !nodes.is_empty()
    {
        let paper_name = state
            .scene
            .occurrence(paper)
            .map(|o| o.name.to_string())
            .unwrap_or_else(|| "Paper".into());
        state.items.push(ExportChangeItem {
            kind: ExportChangeKind::PaperReliefMerged,
            layer_id: state.layer_id(paper),
            layer_name: Some(paper_name.clone()),
        });
        state.account_rect_bytes(
            u64::from(canvas_size[0]),
            u64::from(canvas_size[1]),
            canvas_pixels,
            4,
        )?;
        let replaced = std::mem::take(&mut nodes);
        nodes.push(PsdNode::OriginalGroup {
            name: format!("{paper_name} (original layers)"),
            children: replaced,
            visible: false,
        });
        nodes.push(PsdNode::MergedFilterResult {
            occurrence: paper,
            bake_key: PsdBakeKey::Composite,
            visible: true,
        });
    }

    state.selections.reverse();
    let extra_channels = state.selections.len().min(PSD_MAX_EXTRA_CHANNELS);
    if extra_channels > 0 {
        state.account_rect_bytes(
            u64::from(canvas_size[0]),
            u64::from(canvas_size[1]),
            canvas_pixels,
            extra_channels as u64,
        )?;
    }
    if state.selections.len() > PSD_MAX_EXTRA_CHANNELS {
        let mut dropped_ids: Vec<PortableId> = state.selections[PSD_MAX_EXTRA_CHANNELS..]
            .iter()
            .filter_map(|&h| state.layer_id(h))
            .collect();
        dropped_ids.sort();
        state.items.push(ExportChangeItem {
            kind: ExportChangeKind::AlphaChannelLimitDropped {
                dropped: state.selections.len() - PSD_MAX_EXTRA_CHANNELS,
                dropped_ids,
            },
            layer_id: None,
            layer_name: None,
        });
    }

    let use_psb = canvas_size[0] > PSD_MAX_DIMENSION
        || canvas_size[1] > PSD_MAX_DIMENSION
        || state.requires_psb
        || state.estimated_bytes > PSD_ESTIMATE_THRESHOLD;
    if use_psb {
        state.items.push(ExportChangeItem {
            kind: ExportChangeKind::LargeDocumentPsb,
            layer_id: None,
            layer_name: None,
        });
    }

    Ok(PsdExportAnalysis {
        report: ExportReport {
            items: state.items,
            use_psb,
            estimated_bytes: state.estimated_bytes,
        },
        bakes: state.bakes,
        nodes,
        selections: state.selections,
    })
}

fn has_visible_artwork_above(scene: SceneView<'_>, paper: OccurrenceHandle) -> bool {
    scene.order().iter().copied().any(|h| {
        h != paper
            && scene.visible(h)
            && scene
                .occurrence(h)
                .is_some_and(|o| o.is_artwork() && !matches!(o.content, OccurrenceContent::Stack(_)))
    })
}

fn count_dropped_guides(artwork: &Artwork) -> (usize, usize, usize) {
    let (mut symmetry, mut perspective, mut angled) = (0usize, 0usize, 0usize);
    for (_, _, guides) in artwork.guides.iter() {
        for ruler in &guides.rulers {
            let orthogonal = match &ruler.geometry {
                RulerGeometry::Straight { start, end, parallel: false } => {
                    ((start.x - end.x).abs() < 1e-3 && start.x.is_finite())
                        || ((start.y - end.y).abs() < 1e-3 && start.y.is_finite())
                }
                RulerGeometry::Symmetry { .. } => {
                    symmetry += 1;
                    continue;
                }
                RulerGeometry::Perspective(_) => {
                    perspective += 1;
                    continue;
                }
                _ => false,
            };
            if !orthogonal {
                angled += 1;
            }
        }
    }
    (symmetry, perspective, angled)
}

struct Analyzer<'a> {
    artwork: &'a Artwork,
    scene: SceneView<'a>,
    doc_space: layer_core::color::RgbSpace,
    doc_depth: SampleDepth,
    canvas_size: [u32; 2],
    depth_bytes: u64,
    lit_paper_occ: Option<OccurrenceHandle>,
    items: Vec<ExportChangeItem>,
    bakes: Vec<PsdBakeRequest>,
    baked_keys: BTreeSet<PsdBakeKey>,
    estimated_bytes: u64,
    requires_psb: bool,
    selections: Vec<OccurrenceHandle>,
}

impl<'a> Analyzer<'a> {
    fn layer_id(&self, h: OccurrenceHandle) -> Option<PortableId> {
        self.artwork.occurrences.id(h)
    }

    fn push_bake(&mut self, key: PsdBakeKey, kind: PsdBakeKind) {
        if self.baked_keys.insert(key) {
            self.bakes.push(PsdBakeRequest { key, kind });
        }
    }

    fn account_rect_bytes(
        &mut self,
        bbox_w: u64,
        bbox_h: u64,
        occupied_px: u64,
        channels: u64,
    ) -> Result<(), PsdExportError> {
        if bbox_w == 0 || bbox_h == 0 || channels == 0 {
            return Ok(());
        }
        if bbox_w > u64::from(layer_core::MAX_EXTENT) || bbox_h > u64::from(layer_core::MAX_EXTENT)
        {
            return Err(PsdExportError::InvalidArtwork(
                "layer extent exceeds maximum supported dimensions".into(),
            ));
        }
        if bbox_w > u64::from(PSD_MAX_DIMENSION) || bbox_h > u64::from(PSD_MAX_DIMENSION) {
            self.requires_psb = true;
        }
        let rect_px = bbox_w.saturating_mul(bbox_h);
        let active_px = occupied_px.min(rect_px);
        let raw_active = active_px
            .saturating_mul(self.depth_bytes)
            .saturating_mul(channels);
        let est = if self.depth_bytes == 1 {
            let row_min = 2u64.saturating_add(bbox_w.div_ceil(128).saturating_mul(2));
            let rle_floor = channels.saturating_mul(bbox_h.saturating_mul(row_min));
            let rle_max_row = 2u64
                .saturating_add(bbox_w)
                .saturating_add(bbox_w.div_ceil(128));
            let rle_cap = channels.saturating_mul(bbox_h.saturating_mul(rle_max_row));
            raw_active
                .saturating_add(raw_active / 64)
                .saturating_add(rle_floor)
                .min(rle_cap)
        } else {
            let sparse_overhead = channels.saturating_mul(
                rect_px
                    .saturating_mul(self.depth_bytes)
                    .saturating_div(128)
                    .max(bbox_h.saturating_mul(4)),
            );
            let raw_cap = rect_px
                .saturating_mul(self.depth_bytes)
                .saturating_mul(channels);
            raw_active.saturating_add(sparse_overhead).min(raw_cap)
        };
        self.estimated_bytes = self.estimated_bytes.saturating_add(est);
        Ok(())
    }

    fn tile_bbox(
        data: &layer_core::raster::RasterData,
        plane: RasterPlane,
        domain: [u32; 2],
    ) -> (u64, u64, u64) {
        let mut min_tx = u32::MAX;
        let mut min_ty = u32::MAX;
        let mut max_tx = 0u32;
        let mut max_ty = 0u32;
        let mut count = 0u64;
        for key in data.tiles.keys() {
            if key.plane != plane {
                continue;
            }
            let [tx, ty] = key.coordinate;
            min_tx = min_tx.min(tx);
            min_ty = min_ty.min(ty);
            max_tx = max_tx.max(tx);
            max_ty = max_ty.max(ty);
            count += 1;
        }
        if count == 0 {
            return (0, 0, 0);
        }
        let x0 = u64::from(min_tx).saturating_mul(u64::from(TILE_SIZE));
        let y0 = u64::from(min_ty).saturating_mul(u64::from(TILE_SIZE));
        let x1 = u64::from(max_tx.saturating_add(1))
            .saturating_mul(u64::from(TILE_SIZE))
            .min(u64::from(domain[0]));
        let y1 = u64::from(max_ty.saturating_add(1))
            .saturating_mul(u64::from(TILE_SIZE))
            .min(u64::from(domain[1]));
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        let tile_px = u64::from(TILE_SIZE).saturating_mul(u64::from(TILE_SIZE));
        (w, h, count.saturating_mul(tile_px))
    }

    fn account_mask(&mut self, h: OccurrenceHandle) -> Result<(), PsdExportError> {
        let Some((mask, cov)) = self.scene.mask(h) else {
            return Ok(());
        };
        if mask.inverted {
            self.items.push(ExportChangeItem {
                kind: ExportChangeKind::MaskInversionBaked,
                layer_id: self.layer_id(h),
                layer_name: self.scene.occurrence(h).map(|o| o.name.to_string()),
            });
        }
        let needs_bake =
            !cov.operations.is_empty() || !matches!(cov.raster.try_data(), Some(Ok(_)));
        if needs_bake {
            self.push_bake(
                PsdBakeKey::Mask(mask.source),
                PsdBakeKind::RawMask {
                    coverage: mask.source,
                },
            );
        }
        let (bw, bh, occupied) = match cov.raster.try_data() {
            Some(Ok(data)) if !needs_bake => {
                Self::tile_bbox(&data, RasterPlane::Mask, cov.domain)
            }
            _ => (
                u64::from(cov.domain[0]),
                u64::from(cov.domain[1]),
                u64::from(cov.domain[0]).saturating_mul(u64::from(cov.domain[1])),
            ),
        };
        self.account_rect_bytes(bw, bh, occupied, 1)
    }

    fn account_layer_pixels(&mut self, h: OccurrenceHandle) -> Result<(), PsdExportError> {
        let comp = self.scene.composition();
        let cw = u64::from(comp.size[0]);
        let ch = u64::from(comp.size[1]);
        let canvas_px = cw.saturating_mul(ch);
        let (bw, bh, occupied) = match self.scene.occurrence(h).map(|o| &o.content) {
            Some(OccurrenceContent::Paint(ph)) => match self.artwork.paint.get(*ph) {
                Some(paint) => match paint.raster.try_data() {
                    Some(Ok(data)) if paint.operations.is_empty() && paint.base.is_none() => {
                        Self::tile_bbox(&data, RasterPlane::Color, paint.domain)
                    }
                    _ => (
                        u64::from(paint.domain[0]),
                        u64::from(paint.domain[1]),
                        u64::from(paint.domain[0]).saturating_mul(u64::from(paint.domain[1])),
                    ),
                },
                None => (0, 0, 0),
            },
            Some(OccurrenceContent::Vector(_)) | Some(OccurrenceContent::Objects(_)) => {
                let scope = layer_core::SceneScope::Reference(h);
                let single = self.scene.with_scope(&scope);
                match output_support(single, Reach::Content)
                    .ok()
                    .and_then(|s| s.grid())
                {
                    Some([[x0, y0], [x1, y1]]) => {
                        let w = x1.saturating_sub(x0).max(0) as u64;
                        let h = y1.saturating_sub(y0).max(0) as u64;
                        (w, h, w.saturating_mul(h))
                    }
                    None => (cw, ch, canvas_px),
                }
            }
            Some(OccurrenceContent::Effect(_)) | Some(OccurrenceContent::Stack(_)) => {
                (cw, ch, canvas_px)
            }
            Some(OccurrenceContent::Selection(_)) | None => (0, 0, 0),
        };
        self.account_rect_bytes(bw, bh, occupied, 4)
    }

    fn collect_selections_in_subtree(&mut self, h: OccurrenceHandle) {
        if let Some(occ) = self.scene.occurrence(h)
            && let OccurrenceContent::Stack(child_stack) = occ.content
            && let Some(stack) = self.artwork.stacks.get(child_stack)
        {
            for &entry in stack.entries.iter().rev() {
                if let Some(child_occ) = self.scene.occurrence(entry) {
                    if matches!(child_occ.content, OccurrenceContent::Selection(_)) {
                        self.selections.push(entry);
                    } else if matches!(child_occ.content, OccurrenceContent::Stack(_)) {
                        self.collect_selections_in_subtree(entry);
                    }
                }
            }
        }
    }

    fn pass_through_has_visible_non_psd_filter(&self, stack_h: StackHandle) -> bool {
        let Some(stack) = self.artwork.stacks.get(stack_h) else {
            return false;
        };
        for &h in stack.entries.iter().rev() {
            let Some(occ) = self.scene.occurrence(h) else {
                continue;
            };
            if !occ.visible {
                continue;
            }
            match occ.content {
                OccurrenceContent::Effect(eh) if occ.attachment == layer_core::Attachment::None => {
                    if let Some(app) = self.artwork.effects.get(eh)
                        && matches!(
                            classify_export_effect(
                                app,
                                self.doc_space,
                                self.doc_depth,
                                self.canvas_size
                            ),
                            ExportEffectClassification::NonPsdFilter
                        )
                    {
                        return true;
                    }
                }
                OccurrenceContent::Stack(child)
                    if occ.passes_through()
                        && self.pass_through_has_visible_non_psd_filter(child) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn collect_subtree_members(&self, h: OccurrenceHandle, out: &mut Vec<OccurrenceHandle>) {
        out.push(h);
        if let Some(occ) = self.scene.occurrence(h)
            && let OccurrenceContent::Stack(child_stack) = occ.content
            && let Some(stack) = self.artwork.stacks.get(child_stack)
        {
            for &entry in stack.entries.iter().rev() {
                self.collect_subtree_members(entry, out);
            }
        }
    }

    fn analyze_stack(
        &mut self,
        stack_h: StackHandle,
        mut outer_members: Vec<OccurrenceHandle>,
    ) -> Result<Vec<PsdNode>, PsdExportError> {
        let stack = self
            .artwork
            .stacks
            .get(stack_h)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing stack".into()))?;
        let entries_bottom_to_top: Vec<OccurrenceHandle> =
            stack.entries.iter().rev().copied().collect();

        let mut nodes: Vec<PsdNode> = Vec::new();
        let mut stack_members: Vec<OccurrenceHandle> = Vec::new();

        for h in entries_bottom_to_top {
            let occ = self
                .scene
                .occurrence(h)
                .ok_or_else(|| PsdExportError::InvalidArtwork("missing occurrence".into()))?;

            if matches!(occ.content, OccurrenceContent::Selection(_)) {
                self.selections.push(h);
                continue;
            }

            if occ.attachment == layer_core::Attachment::Effect {
                continue;
            }

            let clipping = occ.attachment.is_clip();
            let attached = self.scene.attached_effects(h).to_vec();

            let mut attached_all = Vec::new();
            let mut has_attached_non_psd = false;
            let mut attached_close_matches = Vec::new();
            for &ah in &attached {
                if let Some(app) = self.scene.effect_application(ah) {
                    attached_all.push((ah, effect_id_and_name(app)));
                    match classify_export_effect(
                        app,
                        self.doc_space,
                        self.doc_depth,
                        self.canvas_size,
                    ) {
                        ExportEffectClassification::NativeAdjustment { close_match } => {
                            if let Some(cm) = close_match {
                                attached_close_matches.push((ah, cm));
                            }
                        }
                        ExportEffectClassification::NonPsdFilter
                        | ExportEffectClassification::Paper
                        | ExportEffectClassification::NonPsdGenerator
                        | ExportEffectClassification::NativeSolidFill
                        | ExportEffectClassification::NativeGradientFill => {
                            has_attached_non_psd = true;
                        }
                    }
                }
            }

            if has_attached_non_psd {
                let type_layer = self.filtered_type_layer(h);
                if type_layer.is_none() {
                    self.report_owner_rasterization(h);
                }
                for (ah, (effect_id, effect_name)) in attached_all {
                    self.items.push(ExportChangeItem {
                        kind: ExportChangeKind::FilterMergedIntoLayer {
                            effect_id,
                            effect_name,
                        },
                        layer_id: self.layer_id(ah),
                        layer_name: Some(occ.name.to_string()),
                    });
                }
                let bake_mask = occ.mask.as_ref().is_some_and(|m| m.enabled);
                if bake_mask {
                    self.items.push(ExportChangeItem {
                        kind: ExportChangeKind::LayerMaskMerged,
                        layer_id: self.layer_id(h),
                        layer_name: Some(occ.name.to_string()),
                    });
                } else {
                    self.account_mask(h)?;
                }
                self.account_layer_pixels(h)?;
                self.collect_selections_in_subtree(h);
                let key = PsdBakeKey::AttachedStack(h);
                self.push_bake(
                    key,
                    PsdBakeKind::LayerWithAttached {
                        owner: h,
                        attached: attached.clone(),
                        bake_mask,
                    },
                );
                nodes.push(PsdNode::BakedLayer {
                    occurrence: h,
                    bake_key: key,
                    clipping,
                    isolated_inner: false,
                    mask_merged: bake_mask,
                    type_layer,
                });
                self.collect_subtree_members(h, &mut stack_members);
                stack_members.extend(&attached);
                continue;
            }

            if !attached.is_empty() {
                for (ah, cm) in attached_close_matches {
                    self.report_close_match(ah, cm);
                }
                let needs_group = !self.scene.clipped(h).is_empty() || clipping;
                let owner_node = self.analyze_single_owner(
                    h,
                    if needs_group { false } else { clipping },
                    needs_group,
                )?;
                let mut adj_nodes = Vec::with_capacity(attached.len());
                for &ah in &attached {
                    self.account_mask(ah)?;
                    adj_nodes.push(PsdNode::Adjustment {
                        occurrence: ah,
                        clipping: true,
                    });
                }
                if needs_group {
                    let mut children = Vec::with_capacity(1 + adj_nodes.len());
                    children.push(owner_node);
                    children.extend(adj_nodes);
                    self.account_mask(h)?;
                    nodes.push(PsdNode::AttachedGroup {
                        owner: h,
                        children,
                        clipping,
                    });
                } else {
                    nodes.push(owner_node);
                    nodes.extend(adj_nodes);
                }
                self.collect_subtree_members(h, &mut stack_members);
                stack_members.extend(&attached);
                continue;
            }

            match occ.content {
                OccurrenceContent::Effect(eh) => {
                    let app = self
                        .artwork
                        .effects
                        .get(eh)
                        .ok_or_else(|| PsdExportError::InvalidArtwork("missing effect".into()))?;
                    match classify_export_effect(
                        app,
                        self.doc_space,
                        self.doc_depth,
                        self.canvas_size,
                    ) {
                        ExportEffectClassification::NativeAdjustment { close_match } => {
                            if let Some(cm) = close_match {
                                self.report_close_match(h, cm);
                            }
                            self.account_mask(h)?;
                            nodes.push(PsdNode::Adjustment {
                                occurrence: h,
                                clipping,
                            });
                            stack_members.push(h);
                        }
                        ExportEffectClassification::NativeSolidFill => {
                            self.account_mask(h)?;
                            self.account_layer_pixels(h)?;
                            nodes.push(PsdNode::SolidFill {
                                occurrence: h,
                                clipping,
                            });
                            stack_members.push(h);
                        }
                        ExportEffectClassification::NativeGradientFill => {
                            self.account_mask(h)?;
                            self.account_layer_pixels(h)?;
                            let key = PsdBakeKey::Layer(h);
                            self.push_bake(
                                key,
                                PsdBakeKind::SingleLayer {
                                    occurrence: h,
                                    canvas_only: true,
                                },
                            );
                            nodes.push(PsdNode::GradientFill {
                                occurrence: h,
                                bake_key: key,
                                clipping,
                            });
                            stack_members.push(h);
                        }
                        ExportEffectClassification::Paper => {
                            if self.lit_paper_occ != Some(h) {
                                self.items.push(ExportChangeItem {
                                    kind: ExportChangeKind::PaperAsPixels,
                                    layer_id: self.layer_id(h),
                                    layer_name: Some(occ.name.to_string()),
                                });
                            }
                            self.account_mask(h)?;
                            self.account_layer_pixels(h)?;
                            let key = PsdBakeKey::Layer(h);
                            self.push_bake(
                                key,
                                PsdBakeKind::SingleLayer {
                                    occurrence: h,
                                    canvas_only: true,
                                },
                            );
                            nodes.push(PsdNode::BakedLayer {
                                occurrence: h,
                                bake_key: key,
                                clipping,
                                isolated_inner: false,
                                mask_merged: false,
                                type_layer: None,
                            });
                            stack_members.push(h);
                        }
                        ExportEffectClassification::NonPsdGenerator => {
                            let (effect_id, effect_name) = effect_id_and_name(app);
                            self.items.push(ExportChangeItem {
                                kind: ExportChangeKind::GeneratorAsPixels {
                                    effect_id,
                                    effect_name,
                                },
                                layer_id: self.layer_id(h),
                                layer_name: Some(occ.name.to_string()),
                            });
                            self.account_mask(h)?;
                            self.account_layer_pixels(h)?;
                            let key = PsdBakeKey::Layer(h);
                            self.push_bake(
                                key,
                                PsdBakeKind::SingleLayer {
                                    occurrence: h,
                                    canvas_only: true,
                                },
                            );
                            nodes.push(PsdNode::BakedLayer {
                                occurrence: h,
                                bake_key: key,
                                clipping,
                                isolated_inner: false,
                                mask_merged: false,
                                type_layer: None,
                            });
                            stack_members.push(h);
                        }
                        ExportEffectClassification::NonPsdFilter => {
                            let (effect_id, effect_name) = effect_id_and_name(app);
                            self.items.push(ExportChangeItem {
                                kind: ExportChangeKind::FilterMergedWithBelow {
                                    effect_id,
                                    effect_name,
                                },
                                layer_id: self.layer_id(h),
                                layer_name: Some(occ.name.to_string()),
                            });
                            let mut members = outer_members.clone();
                            members.extend(&stack_members);
                            members.push(h);
                            let key = PsdBakeKey::PrefixThrough(h);
                            self.push_bake(
                                key,
                                PsdBakeKind::StackPrefix {
                                    through: h,
                                    members,
                                    force_visible: !occ.visible,
                                },
                            );
                            self.account_layer_pixels(h)?;
                            if !nodes.is_empty() {
                                let replaced = std::mem::take(&mut nodes);
                                let group_name = if occ.visible {
                                    format!("{} (original layers)", occ.name)
                                } else {
                                    format!("{} (original layers — hide to show filter)", occ.name)
                                };
                                nodes.push(PsdNode::OriginalGroup {
                                    name: group_name,
                                    children: replaced,
                                    visible: !occ.visible,
                                });
                            }
                            nodes.push(PsdNode::MergedFilterResult {
                                occurrence: h,
                                bake_key: key,
                                visible: occ.visible,
                            });
                            stack_members.push(h);
                        }
                    }
                }
                OccurrenceContent::Stack(child_stack) => {
                    if occ.passes_through()
                        && occ.visible
                        && (!nodes.is_empty() || !outer_members.is_empty())
                        && self.pass_through_has_visible_non_psd_filter(child_stack)
                    {
                        self.collect_non_psd_filters_in_subtree(child_stack);
                        let mut members = outer_members.clone();
                        members.extend(&stack_members);
                        self.collect_subtree_members(h, &mut members);
                        let key = PsdBakeKey::PrefixThrough(h);
                        self.push_bake(
                            key,
                            PsdBakeKind::StackPrefix {
                                through: h,
                                members,
                                force_visible: false,
                            },
                        );
                        self.account_layer_pixels(h)?;
                        self.account_mask(h)?;
                        let child_nodes = self.analyze_stack(child_stack, Vec::new())?;
                        let mut replaced = std::mem::take(&mut nodes);
                        replaced.push(PsdNode::Group {
                            occurrence: h,
                            children: child_nodes,
                            clipping,
                            isolated_inner: false,
                        });
                        nodes.push(PsdNode::OriginalGroup {
                            name: format!("{} (original layers)", occ.name),
                            children: replaced,
                            visible: false,
                        });
                        nodes.push(PsdNode::MergedFilterResult {
                            occurrence: h,
                            bake_key: key,
                            visible: true,
                        });
                        self.collect_subtree_members(h, &mut stack_members);
                    } else {
                        let pass_outer = if occ.passes_through() {
                            let mut combined = outer_members.clone();
                            combined.extend(&stack_members);
                            combined
                        } else {
                            Vec::new()
                        };
                        let children = self.analyze_stack(child_stack, pass_outer)?;
                        self.account_mask(h)?;
                        nodes.push(PsdNode::Group {
                            occurrence: h,
                            children,
                            clipping,
                            isolated_inner: false,
                        });
                        self.collect_subtree_members(h, &mut stack_members);
                    }
                }
                OccurrenceContent::Paint(_)
                | OccurrenceContent::Vector(_)
                | OccurrenceContent::Objects(_) => {
                    let node = self.analyze_single_owner(h, clipping, false)?;
                    nodes.push(node);
                    stack_members.push(h);
                }
                OccurrenceContent::Selection(_) => {}
            }
        }

        outer_members.clear();
        Ok(nodes)
    }

    fn collect_non_psd_filters_in_subtree(&mut self, stack_h: StackHandle) {
        let Some(stack) = self.artwork.stacks.get(stack_h) else {
            return;
        };
        let entries: Vec<OccurrenceHandle> = stack.entries.iter().rev().copied().collect();
        for h in entries {
            let Some(occ) = self.scene.occurrence(h) else {
                continue;
            };
            match occ.content {
                OccurrenceContent::Effect(eh) if occ.attachment == layer_core::Attachment::None => {
                    if let Some(app) = self.artwork.effects.get(eh)
                        && matches!(
                            classify_export_effect(
                                app,
                                self.doc_space,
                                self.doc_depth,
                                self.canvas_size
                            ),
                            ExportEffectClassification::NonPsdFilter
                        )
                    {
                        let (effect_id, effect_name) = effect_id_and_name(app);
                        self.items.push(ExportChangeItem {
                            kind: ExportChangeKind::FilterMergedWithBelow {
                                effect_id,
                                effect_name,
                            },
                            layer_id: self.layer_id(h),
                            layer_name: Some(occ.name.to_string()),
                        });
                    }
                }
                OccurrenceContent::Stack(child) if occ.passes_through() => {
                    self.collect_non_psd_filters_in_subtree(child);
                }
                _ => {}
            }
        }
    }

    fn report_close_match(&mut self, h: OccurrenceHandle, close_match: ExportCloseMatch) {
        let name = self.scene.occurrence(h).map(|o| o.name.to_string());
        let kind = match close_match {
            ExportCloseMatch::Curves => ExportChangeKind::CloseMatchCurves,
            ExportCloseMatch::HueSaturation => ExportChangeKind::CloseMatchHueSaturation,
            ExportCloseMatch::BrightnessContrast => ExportChangeKind::CloseMatchBrightnessContrast,
            ExportCloseMatch::Posterize => ExportChangeKind::CloseMatchPosterize,
            ExportCloseMatch::Threshold => ExportChangeKind::CloseMatchThreshold,
        };
        self.items.push(ExportChangeItem {
            kind,
            layer_id: self.layer_id(h),
            layer_name: name,
        });
    }

    fn report_owner_rasterization(&mut self, h: OccurrenceHandle) {
        let Some(occ) = self.scene.occurrence(h) else {
            return;
        };
        let layer_id = self.layer_id(h);
        let layer_name = Some(occ.name.to_string());
        match occ.content {
            OccurrenceContent::Paint(ph) => {
                if let Some(paint) = self.artwork.paint.get(ph) {
                    if matches!(paint.raster.try_data(), Some(Ok(data)) if data.watercolor.is_some())
                    {
                        self.items.push(ExportChangeItem {
                            kind: ExportChangeKind::WetPaintDry,
                            layer_id,
                            layer_name: layer_name.clone(),
                        });
                    }
                    if occ.color_reduction.is_some() {
                        self.items.push(ExportChangeItem {
                            kind: ExportChangeKind::LayerColorModeToRgb,
                            layer_id,
                            layer_name,
                        });
                    }
                }
            }
            OccurrenceContent::Vector(_) => self.report_vector_pixels(h),
            OccurrenceContent::Objects(_) => {
                self.items.push(ExportChangeItem {
                    kind: ExportChangeKind::ImageObjectAsPixels,
                    layer_id,
                    layer_name,
                });
            }
            _ => {}
        }
    }

    fn analyze_single_owner(
        &mut self,
        h: OccurrenceHandle,
        clipping: bool,
        isolated_inner: bool,
    ) -> Result<PsdNode, PsdExportError> {
        let occ = self
            .scene
            .occurrence(h)
            .ok_or_else(|| PsdExportError::InvalidArtwork("missing occurrence".into()))?;
        if !isolated_inner {
            self.account_mask(h)?;
        }
        match occ.content {
            OccurrenceContent::Paint(ph) => {
                let paint = self
                    .artwork
                    .paint
                    .get(ph)
                    .ok_or_else(|| PsdExportError::InvalidArtwork("missing paint source".into()))?;
                let has_watercolor = matches!(
                    paint.raster.try_data(),
                    Some(Ok(data)) if data.watercolor.is_some()
                );
                if has_watercolor {
                    self.items.push(ExportChangeItem {
                        kind: ExportChangeKind::WetPaintDry,
                        layer_id: self.layer_id(h),
                        layer_name: Some(occ.name.to_string()),
                    });
                }
                if occ.color_reduction.is_some() {
                    self.items.push(ExportChangeItem {
                        kind: ExportChangeKind::LayerColorModeToRgb,
                        layer_id: self.layer_id(h),
                        layer_name: Some(occ.name.to_string()),
                    });
                }
                let direct = !has_watercolor
                    && occ.color_reduction.is_none()
                    && paint.base.is_none()
                    && paint.operations.is_empty()
                    && matches!(paint.raster.try_data(), Some(Ok(_)));
                self.account_layer_pixels(h)?;
                if direct {
                    Ok(PsdNode::DirectPaint {
                        occurrence: h,
                        clipping,
                        isolated_inner,
                    })
                } else {
                    let key = PsdBakeKey::Layer(h);
                    self.push_bake(
                        key,
                        PsdBakeKind::SingleLayer {
                            occurrence: h,
                            canvas_only: false,
                        },
                    );
                    Ok(PsdNode::BakedLayer {
                        occurrence: h,
                        bake_key: key,
                        clipping,
                        isolated_inner,
                        mask_merged: false,
                        type_layer: None,
                    })
                }
            }
            OccurrenceContent::Vector(_) => self.analyze_vector(h, clipping, isolated_inner),
            OccurrenceContent::Objects(_) => {
                self.items.push(ExportChangeItem {
                    kind: ExportChangeKind::ImageObjectAsPixels,
                    layer_id: self.layer_id(h),
                    layer_name: Some(occ.name.to_string()),
                });
                self.account_layer_pixels(h)?;
                let key = PsdBakeKey::Layer(h);
                self.push_bake(
                    key,
                    PsdBakeKind::SingleLayer {
                        occurrence: h,
                        canvas_only: false,
                    },
                );
                Ok(PsdNode::BakedLayer {
                    occurrence: h,
                    bake_key: key,
                    clipping,
                    isolated_inner,
                    mask_merged: false,
                    type_layer: None,
                })
            }
            OccurrenceContent::Stack(child_stack) => {
                let children = self.analyze_stack(child_stack, Vec::new())?;
                Ok(PsdNode::Group {
                    occurrence: h,
                    children,
                    clipping,
                    isolated_inner,
                })
            }
            OccurrenceContent::Effect(_) | OccurrenceContent::Selection(_) => {
                Err(PsdExportError::InvalidArtwork(
                    "unexpected attachment owner kind".into(),
                ))
            }
        }
    }
}

impl Analyzer<'_> {
    fn split_texts(&self, h: OccurrenceHandle) -> Option<SplitVector> {
        let OccurrenceContent::Vector(vector) = self.scene.occurrence(h)?.content else {
            return None;
        };
        let object = self.artwork.vectors.get(vector).filter(|object| has_text(object))?;
        Some(split_vector(object, self.scene.layer_origin(Some(h)), self.doc_space))
    }

    fn report_layer(&mut self, h: OccurrenceHandle, kind: ExportChangeKind) {
        self.items.push(ExportChangeItem {
            kind,
            layer_id: self.layer_id(h),
            layer_name: self.scene.occurrence(h).map(|occ| occ.name.to_string()),
        });
    }

    fn report_text_losses(&mut self, h: OccurrenceHandle, losses: BTreeSet<ExportTextLoss>) {
        if !losses.is_empty() {
            let settings = losses.into_iter().collect();
            self.report_layer(h, ExportChangeKind::TextLosesWhenEdited { settings });
        }
    }

    fn analyze_vector(
        &mut self,
        h: OccurrenceHandle,
        clipping: bool,
        isolated_inner: bool,
    ) -> Result<PsdNode, PsdExportError> {
        let split = self.split_texts(h).filter(|split| split.has_type());
        let Some(split) = split else {
            self.report_vector_pixels(h);
            self.account_layer_pixels(h)?;
            let bake_key = PsdBakeKey::Layer(h);
            self.push_bake(
                bake_key,
                PsdBakeKind::SingleLayer {
                    occurrence: h,
                    canvas_only: false,
                },
            );
            return Ok(PsdNode::BakedLayer {
                occurrence: h,
                bake_key,
                clipping,
                isolated_inner,
                mask_merged: false,
                type_layer: None,
            });
        };
        if split.paths_as_pixels {
            self.report_layer(h, ExportChangeKind::VectorAsPixels);
        }
        if split.texts_as_pixels {
            self.report_layer(h, ExportChangeKind::TextAsPixels);
        }
        self.report_text_losses(h, split.losses);
        let mut parts = self.plan_vector_parts(h, split.parts, &mut 0)?;
        Ok(match (parts.len(), parts.pop()) {
            (1, Some(PsdVectorPart::Layer { bake_key, type_layer })) => PsdNode::BakedLayer {
                occurrence: h,
                bake_key,
                clipping,
                isolated_inner,
                mask_merged: false,
                type_layer,
            },
            (_, last) => {
                parts.extend(last);
                PsdNode::VectorGroup { occurrence: h, parts, clipping, isolated_inner }
            }
        })
    }

    fn plan_vector_parts(
        &mut self,
        h: OccurrenceHandle,
        parts: Vec<VectorPart>,
        next: &mut u32,
    ) -> Result<Vec<PsdVectorPart>, PsdExportError> {
        let mut planned = Vec::with_capacity(parts.len());
        for part in parts {
            let (content, type_layer) = match part {
                VectorPart::Pixels(content) => (content, None),
                VectorPart::Type(layer, content) => (content, Some(Arc::from(layer))),
                VectorPart::Group { name, opacity, visible, parts } => {
                    let parts = self.plan_vector_parts(h, parts, next)?;
                    planned.push(PsdVectorPart::Group { name, opacity, visible, parts });
                    continue;
                }
            };
            let bake_key = PsdBakeKey::VectorPart(h, *next);
            *next += 1;
            self.account_layer_pixels(h)?;
            self.push_bake(bake_key, PsdBakeKind::VectorPart { occurrence: h, content });
            planned.push(PsdVectorPart::Layer { bake_key, type_layer });
        }
        Ok(planned)
    }

    fn report_vector_pixels(&mut self, h: OccurrenceHandle) {
        let (paths, texts) = match self.scene.occurrence(h).map(|occ| &occ.content) {
            Some(OccurrenceContent::Vector(vector)) => {
                self.artwork.vectors.get(*vector).map_or((true, false), |object| {
                    let texts = has_text(object);
                    (!texts || object.path_count() > 0, texts)
                })
            }
            _ => return,
        };
        if paths {
            self.report_layer(h, ExportChangeKind::VectorAsPixels);
        }
        if texts {
            self.report_layer(h, ExportChangeKind::TextAsPixels);
        }
    }

    fn filtered_type_layer(&mut self, h: OccurrenceHandle) -> Option<Arc<TypeLayer>> {
        let split = self.split_texts(h)?;
        let Ok([VectorPart::Type(mut layer, _)]) = <[_; 1]>::try_from(split.parts) else {
            return None;
        };
        let mut losses = split.losses;
        losses.insert(ExportTextLoss::Filters);
        if layer.outline.take().is_some() {
            losses.insert(ExportTextLoss::Outlines);
        }
        self.report_text_losses(h, losses);
        Some(Arc::from(layer))
    }
}

fn effect_id_and_name(app: &layer_core::EffectApplication) -> (String, String) {
    let id = app.program.id.to_string();
    let name = match &app.program.label {
        layer_core::ResourceLabel::Literal(text) => text.to_string(),
        layer_core::ResourceLabel::Message { .. } => humanize_effect_id(&id),
    };
    (id, name)
}

fn humanize_effect_id(id: &str) -> String {
    id.split('_')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
