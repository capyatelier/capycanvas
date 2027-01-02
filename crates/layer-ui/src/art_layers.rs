//! Artwork commands and gestures. Native layer panels only render this model.
use super::*;
use layer_core::{Attachment, Edit, LayerBlend, Point, Selection, CoverageSnapshot};
use layer_core::authored::{Occurrence, OccurrenceContent, OccurrenceHandle, PaintSource, RecordChange, SourceTarget, Stack, StackHandle};
use super::session::{occurrence_handle, occurrence_token};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

type PreviewGeometry = ([i64; 2], [u32; 2], Option<(layer_core::authored::CoverageHandle, [i64; 2], [u32; 2], bool)>, Option<layer_core::color::ColorReduction>);
type GeneratorPreview = (layer_core::authored::EffectApplication, Arc<layer_core::EffectProgram>,
    ([u32; 2], layer_core::BlendSpace, layer_core::color::DocumentColor));
type PreviewRevision = (Option<std::sync::Weak<layer_core::color::source::SourceImage>>, Option<GeneratorPreview>, PreviewGeometry, Option<layer_core::authored::vector::VectorObject>, u64);

#[derive(Default)]
pub(super) struct PreviewRevisions {
    occurrences: std::collections::BTreeMap<OccurrenceHandle, PreviewRevision>,
    next: u64,
}
impl PreviewRevisions {
    pub(super) fn update(&mut self, document: &Document) {
        let scene = document.scene();
        for &handle in scene.order() {
            self.update_handle(document, handle);
        }
        self.occurrences.retain(|handle, _| scene.position(*handle).is_some());
    }
    pub(super) fn update_handle(&mut self, document: &Document, handle: OccurrenceHandle) {
        let scene = document.scene();
        let Some(occurrence) = scene.occurrence(handle) else {
            return;
        };
        let composition = document.composition();
        let source = scene.paint_source(handle).and_then(|paint| paint.base.as_ref()).map(|base| Arc::downgrade(base.image.storage()));
        let generator = match occurrence.content {
            OccurrenceContent::Effect(effect) => document.artwork.effects.get(effect).and_then(|application| {
                (application.program.kind == layer_core::EffectKind::Generator).then_some((application, &application.program))
            }),
            _ => None,
        };
        let environment = (composition.size, composition.blend, composition.color);
        let geometry = (occurrence.offset, scene.local_extent(handle),
            occurrence.mask.as_ref().map(|mask| (mask.source, mask.offset, document.artwork.coverage.get(mask.source).unwrap().domain, mask.linked)), occurrence.color_reduction);
        let vector = scene.vector_layer(handle);
        let same = self.occurrences.get(&handle).is_some_and(|(a, c, previous, drawn, _)| {
            let source = match (a, &source) { (Some(a), Some(b)) => a.ptr_eq(b), (None, None) => true, _ => false };
            let vector = match (drawn, vector) { (Some(a), Some(b)) => a.same_root(b), (None, None) => true, _ => false };
            let generator = match (c, generator) { (Some(a), Some((application, program))) => a.0 == *application && (Arc::ptr_eq(&a.1, program) || a.1 == *program) && a.2 == environment, (None, None) => true, _ => false };
            source && generator && vector && *previous == geometry
        });
        if !same {
            self.next = self.next.wrapping_add(1);
            let generator = generator.map(|(application, program)| (application.clone(), program.clone(), environment));
            self.occurrences.insert(handle, (source, generator, geometry, vector.cloned(), self.next));
        }
    }
    pub(super) fn id(&self, handle: OccurrenceHandle) -> u64 { self.occurrences.get(&handle).map_or(0, |value| value.4) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerCanvasTool {
    #[default]
    Paint,
    Move,
    EditPoints,
    CorrectLine,
    Text,
    Balloon,
    Transform,
    Crop,
    Select,
    Selection { kind: SelectionTool },
    SelectColor { source: RegionSource },
    LassoFill,
    EncloseFill { source: RegionSource },
    PaintUnfilled { source: RegionSource },
    Hand,
    Zoom,
    RotateView,
    PickVisible,
    PickLayer,
    Region {
        fill: bool,
        source: RegionSource,
    },
    Gradient {shape:layer_core::GradientShape},
    Figure {
        shape: FigureShape,
        paint: FigurePaint,
    },
    Ruler {
        kind: RulerKind,
    },
    RefineEdge,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionSource {
    #[default]
    Auto,
    Visible,
    Editing,
    Reference,
}
impl std::hash::Hash for LayerCanvasTool {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match *self {
            Self::Selection { kind } => kind.hash(state),
            Self::SelectColor { source } | Self::EncloseFill { source } | Self::PaintUnfilled { source } => source.hash(state),
            Self::Region { fill, source } => { fill.hash(state); source.hash(state); }
            Self::Gradient { shape } => shape.hash(state),
            Self::Figure { shape, paint } => { shape.hash(state); std::mem::discriminant(&paint).hash(state); }
            Self::Ruler { kind } => kind.hash(state),
            Self::Paint | Self::Move | Self::EditPoints | Self::CorrectLine | Self::Text | Self::Balloon | Self::Transform | Self::Crop | Self::Select
            | Self::LassoFill | Self::Hand | Self::Zoom | Self::RotateView | Self::PickVisible | Self::PickLayer | Self::RefineEdge => {}
        }
    }
}
impl LayerCanvasTool {
    pub fn encloses(self)->bool {matches!(self,Self::EncloseFill {..}|Self::PaintUnfilled {..})}
    pub fn navigation(self) -> Option<crate::NavigationMode> {
        match self {
            Self::Hand => Some(crate::NavigationMode::Pan),
            Self::Zoom => Some(crate::NavigationMode::Zoom),
            Self::RotateView => Some(crate::NavigationMode::Rotate),
            _ => None,
        }
    }
    pub fn region(self) -> Option<(bool, RegionSource, bool)> {
        match self {
            Self::Region { fill, source } => Some((fill, source, true)),
            Self::EncloseFill { source } | Self::PaintUnfilled {source} => Some((true, source, true)),
            Self::SelectColor { source } => Some((false, source, false)),
            _ => None,
        }
    }
    pub fn selection_tool(self) -> Option<SelectionTool> {
        match self {
            Self::Select => Some(SelectionTool::Lasso),
            Self::Selection { kind } => Some(kind),
            Self::Region { fill: false, .. } => Some(SelectionTool::Wand),
            Self::SelectColor { .. } => Some(SelectionTool::Color),
            _ => None,
        }
    }
    pub fn picks_color(self) -> bool {
        matches!(self, Self::PickVisible | Self::PickLayer)
    }
    pub fn draws(self) -> bool {
        matches!(self, Self::Paint | Self::LassoFill | Self::EncloseFill { .. } | Self::PaintUnfilled {..} | Self::Region { fill: true, .. }
            | Self::Gradient { .. } | Self::Figure { .. })
    }
    pub fn returns_to_artwork(self) -> bool {
        (self.selection_tool().is_some() && self.selection_tool() != Some(SelectionTool::Tonal))
            || matches!(
                self,
                Self::Transform | Self::Crop | Self::Move | Self::EditPoints | Self::CorrectLine
                    | Self::LassoFill | Self::EncloseFill { .. } | Self::PaintUnfilled { .. } | Self::Figure { .. }
            )
    }
}
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LayersView {
    pub tool: LayerCanvasTool,
    pub balloon_shape: super::text_balloon::BalloonShape,
    pub selection_tool: SelectionTool,
    pub has_selection: bool,
    pub quick_mask: bool,
    pub vector_editing: bool,
    pub vector_transform_active: bool,
    pub mask_editing: Option<MaskEditingView>,
    pub selection_resize: Option<super::selection_refine::SelectionRefineView>,
    pub canvas_size: Option<super::canvas_size::CanvasSizeView>,
    pub image_size: Option<super::image_size::ImageSizeView>,
    pub frequency_separation: Option<super::retouch_layers::FrequencySeparationView>,
    pub can_reference: bool,
    pub can_delete: bool,
    pub references_selected: bool,
    pub reference_action_label: std::sync::Arc<str>,
    /// Header target remains available even inside a collapsed group.
    pub editing_layer: Option<LayerState>,
    pub opacity_popup: Option<u64>,
    pub opacity_surface: u64,
    pub opacity_generation: u64,
    pub working_generation: u64,
    pub rename_layer: Option<u64>,
    pub controls: LayerControls,
    pub attachment: LayerAttachmentControl,
    pub add_filter: Option<ContextMenu>,
    pub blend_menu: Option<ContextMenu>,
    pub add_paper: Option<PropertyActionView>,
    pub connections: Vec<LayerConnection>,
    /// Footer buttons in display order; a footer narrower than a button's
    /// `min_width` lists it at the top of the actions menu instead.
    pub footer: Vec<LayerFooterSlot>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerFooterButton { NewLayer, NewVectorLayer, NewText, NewGroup, NewSelectionLayer, AddMask, AddFilter, ImportImage, Delete }
impl LayerFooterButton {
    pub const ORDER: [Self; 9] = [Self::NewLayer, Self::NewVectorLayer, Self::NewText, Self::NewGroup, Self::NewSelectionLayer, Self::AddMask, Self::AddFilter, Self::ImportImage, Self::Delete];
    const PRIORITY: [Self; 9] = [Self::NewLayer, Self::NewVectorLayer, Self::Delete, Self::AddMask, Self::AddFilter, Self::NewGroup, Self::ImportImage, Self::NewSelectionLayer, Self::NewText];
    /// The narrowest footer, insets included, that holds this button, every
    /// button that outranks it and the actions button at the trailing edge.
    pub fn min_width(self) -> f32 {
        let rank = Self::PRIORITY.iter().position(|button| *button == self).unwrap_or(Self::PRIORITY.len()) as f32 + 1.;
        let m = crate::PANEL_CONTROL_METRICS;
        2. * crate::LAYER_EDGE_INSET + (rank + 1.) * m.control_height + rank * m.compound_spacing
    }
    pub fn min_width_for(self, scale: Option<crate::DrawerScale>) -> f32 {
        let Some(scale) = scale else { return self.min_width() };
        let rank = Self::PRIORITY.iter().position(|button| *button == self).unwrap_or(Self::PRIORITY.len()) as f32 + 1.;
        2. * scale.layer_edge_inset() + (rank + 1.) * scale.layer_action_button() + rank * scale.layer_gap_xs()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LayerFooterSlot {
    pub button: LayerFooterButton,
    pub min_width: f32,
    pub item: ContextMenuItem,
}
impl LayerFooterSlot {
    pub fn shown(&self, width: f32) -> bool { width + 0.5 >= self.min_width }
    pub fn shown_for(&self, width: f32, scale: Option<crate::DrawerScale>) -> bool {
        width + 0.5 >= self.button.min_width_for(scale)
    }
}
/// The footer buttons a footer of `width` moves into its actions menu.
pub fn layer_footer_overflow(footer: &[LayerFooterSlot], width: f32) -> Vec<ContextMenuItem> {
    layer_footer_overflow_for(footer, width, None)
}
pub fn layer_footer_overflow_for(footer: &[LayerFooterSlot], width: f32, scale: Option<crate::DrawerScale>) -> Vec<ContextMenuItem> {
    footer.iter().filter(|slot| !slot.shown_for(width, scale)).map(|slot| slot.item.clone()).collect()
}
impl LayersView {
    pub(crate) fn dialogs(&self) -> impl PartialEq + use<'_> {
        (&self.canvas_size, &self.image_size, &self.selection_resize, &self.frequency_separation)
    }
    pub fn presented_rows(&self, rows: &[LayerState]) -> usize { rows.len() + usize::from(self.add_paper.is_some()) }
    pub fn drawer_reveal_row(&self, rows: &[LayerState], epoch: u64, previous: Option<(u64, Option<u64>)>) -> Option<u32> {
        let id = self.editing_layer.as_ref().map(|layer| layer.id);
        if previous == Some((epoch, id)) { return None; }
        rows.iter().position(|row| Some(row.id) == id).map(|index| index as u32)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct LayerControls {
    pub opacity: bool,
    pub blend: bool,
    pub alpha_lock: bool,
    pub edit_lock: bool,
    pub mask: bool,
    pub fill: bool,
}
/// Only a paint layer's mask can be baked into its pixels.
pub(super) fn apply_mask_refusal(kind: LayerKind, l: &Localizer) -> Option<std::sync::Arc<str>> {
    match kind {
        LayerKind::Paint | LayerKind::Object => None,
        LayerKind::Group => Some(l.text(MessageId::COMMANDS_REFUSAL_ART_LAYERS_A_GROUP_S_MASK_CAN_T_BE_APPLIED_ON_ITS_OWN_MERGE_GROUP_APPLIES_IT)),
        LayerKind::Effect => Some(l.text(MessageId::COMMANDS_REFUSAL_ART_LAYERS_AN_EFFECT_LAYER_S_MASK_SETS_WHERE_THE_EFFECT_SHOWS_IT_CAN_T_BE_APPLIED)),
        LayerKind::Selection => Some(l.text(MessageId::COMMANDS_REFUSAL_ART_LAYERS_ONLY_A_PAINT_LAYER_S_MASK_CAN_BE_APPLIED)),
    }
}
impl LayerControls {
    pub(super) fn for_layer(doc: &Document, id: OccurrenceHandle, l: &Occurrence) -> Self {
        let unlocked = !doc.is_locked(id);
        let editable = l.kind() != LayerKind::Selection;
        Self {
            opacity: editable && unlocked,
            blend: editable && unlocked,
            alpha_lock: l.kind() == LayerKind::Paint && unlocked,
            edit_lock: !doc.scene().parent(id).is_some_and(|p| doc.is_locked(p)),
            mask: editable && unlocked && !layer_core::paper::is_paper_layer(doc.scene(), id),
            fill: l.kind() == LayerKind::Paint && !doc.is_pixels_locked(id) && !matches!(doc.working.target, Some(SourceTarget::Coverage(_))),
        }
    }
}

pub(super) fn swipe_actions(doc: &Document, id: OccurrenceHandle, layer: &Occurrence, can_delete: bool, l: &Localizer) -> Vec<crate::LayerSwipeAction> {
    let token = occurrence_token(id);
    vec![
        crate::LayerSwipeAction {id:"lock", label:l.text(if layer.locked {MessageId::RESOURCES_LAYER_SWIPE_UNLOCK} else {MessageId::RESOURCES_LAYER_SWIPE_LOCK}),
            enabled:LayerControls::for_layer(doc, id, layer).edit_lock, action:LayerAction::Lock {id:token, value:!layer.locked}},
        crate::LayerSwipeAction {id:"duplicate", label:l.text(MessageId::RESOURCES_LAYER_MENU_DUPLICATE),
            enabled:doc.validate_duplicate_layers(&[id]).is_ok(), action:LayerAction::Duplicate {id:token}},
        crate::LayerSwipeAction {id:"delete", label:l.text(MessageId::COMMON_DELETE), enabled:can_delete, action:LayerAction::Delete {id:token}},
    ]
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum NewContent { Paint, Group, Vector }
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum NewPlacement { Above, Clipped, Below, Under }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerEditTarget {
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub working_generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quick_mask: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rename_layer: Option<u64>,
}
impl LayerEditTarget {
    pub fn document(epoch: u64) -> Self {
        Self { epoch, working_generation: None, revision: None, quick_mask: None, rename_layer: None }
    }
    pub fn working(epoch: u64, working_generation: u64, quick_mask: bool) -> Self {
        Self { epoch, working_generation: Some(working_generation), revision: None, quick_mask: Some(quick_mask), rename_layer: None }
    }
    pub fn drop(epoch: u64, revision: u64, working_generation: u64) -> Self {
        Self { epoch, working_generation: Some(working_generation), revision: Some(revision), quick_mask: None, rename_layer: None }
    }
    pub fn rename(epoch: u64, layer: u64) -> Self {
        Self { epoch, working_generation: None, revision: None, quick_mask: None, rename_layer: Some(layer) }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum LayerAction {
    CloseOpacity { #[serde(default, skip_serializing_if = "Option::is_none")] generation: Option<u64> },
    New {
        group: bool,
        clipped: bool,
    },
    NewVector,
    NewBelow,
    Select {
        id: u64,
        mask: bool,
    },
    SelectContent {
        id: u64,
    },
    SelectRow {
        id: u64,
        extend: bool,
        toggle: bool,
    },
    /// Toggle row selection without changing the content/mask editing target.
    ToggleSelection {
        id: u64,
    },
    Context {
        id: u64,
        mask: bool,
    },
    BeginRename {
        id: u64,
    },
    CancelRename,
    SelectAllLayers {
        selected: bool,
    },
    GroupSelected,
    Ungroup {
        id: u64,
    },
    LeaveVectorGroup,
    /// Flatten Image without asking, as accepted from its notice.
    Flatten,
    DeleteSelected,
    DuplicateSelected,
    Visibility {
        id: u64,
        value: bool,
    },
    VisibilitySweep {
        phase: ContactPhase,
        id: Option<u64>,
        value: bool,
    },
    ShowParents {
        id: u64,
    },
    ShowAll,
    SoloSelected,
    Solo {
        id: u64,
    },
    Clear {
        id: u64,
    },
    RepairSourceProfile { id: u64 },
    RasterizeSource { id: u64 },
    CopyMask {
        id: u64,
    },
    PasteMask {
        id: u64,
    },
    MaskSelection {
        id: u64,
        hide: bool,
    },
    /// Checked selections add references; the lone editing target toggles off.
    ReferenceSelection,
    Rename {
        id: u64,
        name: String,
    },
    Duplicate {
        id: u64,
    },
    Delete {
        id: u64,
    },
    ToggleAlphaLock {
        id: u64,
    },
    ToggleActiveAlphaLock,
    AlphaLock {
        id: u64,
        value: bool,
    },
    Lock {
        id: u64,
        value: bool,
    },
    PositionLock {
        id: u64,
        value: bool,
    },
    PixelsLock {
        id: u64,
        value: bool,
    },
    ToggleActivePositionLock,
    ToggleActivePixelsLock,
    Clip {
        id: u64,
        value: bool,
    },
    ToggleActiveClip,
    SelectAdjacent {
        above: bool,
    },
    AttachEffect {
        id: u64,
        owner: u64,
    },
    TogglePassThrough {
        id: u64,
    },
    Blend {
        id: u64,
        value: u32,
    },
    Reference {
        id: u64,
    },
    AddMask {
        id: u64,
        replace: bool,
    },
    DeleteMask {
        id: u64,
    },
    ApplyMask {
        id: u64,
    },
    FillSelection,
    EnableMask {
        id: u64,
        value: bool,
    },
    LinkMask {
        id: u64,
        value: bool,
    },
    ShowMask {
        id: u64,
        value: bool,
    },
    InvertMask {
        id: u64,
    },
    ClearMask {
        id: u64,
        reveal: bool,
    },
    Tool {
        tool: LayerCanvasTool,
    },
    MoveLayer {
        id: u64,
    },
    Deselect,
    InvertSelection,
    Collapse {
        id: u64,
    },
    Reparent {
        id: u64,
        parent: Option<u64>,
        index: u32,
    },
    Drop {
        id: u64,
        target: u64,
        fraction: f32,
        #[serde(default)]
        surface: LayerDropSurface,
    },
}
pub use layer_core::OccurrenceDropPosition as LayerDropPosition;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerDropSurface { #[default] Row, Thumbnail }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerDropHint { pub target: u64, pub position: LayerDropPosition, pub effect_owner: Option<u64> }
pub fn image_drop_position(group: bool, bottom_paper: bool, fraction: f32) -> LayerDropPosition {
    if group && (0.25..0.75).contains(&fraction) { LayerDropPosition::Into }
    else if fraction < 0.5 || bottom_paper { LayerDropPosition::Above } else { LayerDropPosition::Below }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayerDropBand { Top, UpperMiddle, LowerMiddle, Bottom }
impl LayerDropBand {
    pub fn at(fraction: f32) -> Self {
        if fraction < 0.25 { Self::Top }
        else if fraction < 0.5 { Self::UpperMiddle }
        else if fraction < 0.75 { Self::LowerMiddle }
        else { Self::Bottom }
    }
    pub(crate) fn fraction(self) -> f32 {
        match self { Self::Top => 0., Self::UpperMiddle => 0.25, Self::LowerMiddle => 0.5, Self::Bottom => 0.75 }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerDropProbe {
    pub request: u64,
    pub contact: u64,
    pub document_epoch: u64,
    pub document_revision: u64,
    pub workspace: Option<String>,
    pub source: u64,
    pub target: u64,
    pub band: LayerDropBand,
    pub surface: LayerDropSurface,
}
impl LayerDropProbe {
    pub fn matches_context(&self, epoch: u64, revision: u64, workspace: Option<&str>) -> bool {
        self.document_epoch == epoch && self.document_revision == revision && self.workspace.as_deref() == workspace
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerDropReceipt { pub probe: LayerDropProbe, pub hint: Option<LayerDropHint> }
/// Captured destination for an external image insertion. Resolve and validate
/// again against the same document revision when prepared sources arrive.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageLayerDestination {
    #[serde(serialize_with = "serialize_occurrence_token", deserialize_with = "deserialize_occurrence_token")]
    pub target: OccurrenceHandle,
    pub position: LayerDropPosition,
}
fn serialize_occurrence_token<S: serde::Serializer>(handle: &OccurrenceHandle, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(occurrence_token(*handle))
}
fn deserialize_occurrence_token<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<OccurrenceHandle, D::Error> {
    occurrence_handle(u64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}
/// Identity and document-space destination captured before a host yields to a
/// picker, provider or decoder. Camera changes never retarget an accepted drop.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ImagePlacementContext {
    pub epoch: u64,
    pub revision: u64,
    pub target: Option<SourceTarget>,
    pub center: Option<Point>,
    pub destination: Option<ImageLayerDestination>,
}
#[derive(Clone,Debug,Default,PartialEq,Serialize,Deserialize)]
pub struct GradientToolSettings {
    pub definition:Option<layer_core::GradientDefinition>,
    pub shape:layer_core::GradientShape,
}
struct VisibilitySweep {
    value: bool,
    solo: Option<std::collections::BTreeMap<OccurrenceHandle, bool>>,
    before: Vec<(OccurrenceHandle, bool)>,
}
#[derive(Default)]
pub(super) struct LayerInteraction {
    pub touches: crate::session::layer_gestures::LayerTouches,
    pub tool: LayerCanvasTool,
    pub collapsed: BTreeSet<OccurrenceHandle>,
    pub clipboard_mask: Option<(CoverageSnapshot, [i64; 2])>,
    pub path: Vec<Point>,
    pub fill_texture: Option<layer_core::FillTexture>,
    pub symmetry: Option<layer_core::Symmetry>,
    original: Option<(OccurrenceHandle, Occurrence)>,
    visibility_sweep: Option<VisibilitySweep>,
    pub changed: bool,
    pub gradient: GradientToolSettings,
    pub gradient_before: Option<GradientToolSettings>,
    pub gradient_stop: usize,
    pub figure: (FigureShape, FigurePaint),
    pub vector_transform_return: Option<(OccurrenceHandle, LayerCanvasTool)>,
}
impl LayerInteraction {
    pub fn sweeping_visibility(&self) -> bool { self.visibility_sweep.is_some() }
    pub fn moving_mask(&self) -> bool { self.original.is_some() }
    pub fn depth(&self, doc: &Document, id: OccurrenceHandle) -> u32 {
        let scene = doc.scene();
        let mut parent = scene.parent(id);
        let mut depth = 0;
        while let Some(id) = parent {
            depth += 1;
            parent = scene.parent(id);
        }
        depth
    }
    pub fn hidden_by_group(&self, doc: &Document, id: OccurrenceHandle) -> bool {
        let scene = doc.scene();
        let mut parent = scene.parent(id);
        while let Some(id) = parent {
            if self.collapsed.contains(&id) { return true; }
            parent = scene.parent(id);
        }
        false
    }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn layer_document_target(&self) -> LayerEditTarget {
        LayerEditTarget::document(self.state.document_file.epoch)
    }
    pub(super) fn layer_working_target(&self) -> LayerEditTarget {
        LayerEditTarget::working(
            self.state.document_file.epoch,
            self.engine.document().working.generation,
            self.selection_masks.quick(),
        )
    }
    pub(super) fn layer_target_is_live(&self, target: LayerEditTarget) -> bool {
        self.state.document_file.epoch == target.epoch
            && target.working_generation.is_none_or(|g| self.engine.document().working.generation == g)
            && target.revision.is_none_or(|r| self.engine.document().revision == r)
            && target.quick_mask.is_none_or(|q| self.selection_masks.quick() == q)
            && target.rename_layer.is_none_or(|id| self.state.layer_tools.rename_layer == Some(id))
    }
    pub(super) fn stale_layer_edit(&self, action: &UiAction) -> bool {
        match action {
            UiAction::LayerEdit { target, .. } => !self.layer_target_is_live(*target),
            UiAction::Phone { action: PhoneAction::MenuActivate { action, .. } } => self.stale_layer_edit(action),
            _ => false,
        }
    }
    pub(super) fn wrap_layer_action(&self, action: LayerAction) -> UiAction {
        match action {
            LayerAction::CloseOpacity { .. } | LayerAction::Tool { .. } | LayerAction::LeaveVectorGroup => UiAction::Layer { action },
            LayerAction::DeleteSelected
            | LayerAction::Delete { id: 0 }
            | LayerAction::DuplicateSelected
            | LayerAction::GroupSelected
            | LayerAction::SoloSelected
            | LayerAction::ReferenceSelection
            | LayerAction::FillSelection
            | LayerAction::New { group: true, .. }
            | LayerAction::New { clipped: true, .. }
            | LayerAction::NewBelow
            | LayerAction::Clear { .. }
            | LayerAction::Lock { .. }
            | LayerAction::PositionLock { .. }
            | LayerAction::PixelsLock { .. }
            | LayerAction::Blend { .. }
            | LayerAction::ToggleActiveAlphaLock
            | LayerAction::ToggleActivePositionLock
            | LayerAction::ToggleActivePixelsLock
            | LayerAction::ToggleActiveClip
            | LayerAction::SelectAdjacent { .. } => UiAction::layer_edit(self.layer_working_target(), UiAction::Layer { action }),
            _ => UiAction::layer_edit(self.layer_document_target(), UiAction::Layer { action }),
        }
    }
    pub(super) fn selected_layers(&self) -> &BTreeSet<OccurrenceHandle> {
        &self.engine.document().working.layer_selection
    }
    pub(super) fn set_selected_layers(&mut self, selected: BTreeSet<OccurrenceHandle>) -> Result<(), String> {
        if self.selected_layers() == &selected { return Ok(()); }
        let mut working = self.engine.document().working.clone();
        working.layer_selection = selected;
        self.layer_edit(Edit::Working(working))
    }
    fn select_layer_row(&mut self, id: u64, extend: bool, toggle: bool) -> Result<(), String> {
        let handle = occurrence_handle(id)?;
        {
            let doc = self.engine.document();
            if doc.scene().occurrence(handle).is_none() || self.layer_interaction.hidden_by_group(doc, handle) {
                return Err(self.localization().text(MessageId::RESOURCES_ERROR_UNKNOWN_LAYER).to_string());
            }
        }
        let doc = self.engine.document();
        let mut working = doc.working.clone();
        if toggle && !extend {
            if !working.layer_selection.remove(&handle) { working.layer_selection.insert(handle); }
            working.layer_anchor = Some(handle);
        } else if extend {
            let visible: Vec<_> = doc.ordered_layers().iter().copied()
                .filter(|h| !self.layer_interaction.hidden_by_group(doc, *h)).collect();
            let (rows, from) = crate::row_group::rows_between(&visible, working.layer_anchor, handle).unwrap();
            (working.layer_selection, working.layer_anchor) = (rows.iter().copied().collect(), Some(from));
        } else {
            if working.occurrence != Some(handle) || !working.layer_selection.contains(&handle) {
                let selected = working.layer_selection;
                self.layer_action(LayerAction::Select { id, mask: false })?;
                if selected.contains(&handle) { self.set_selected_layers(selected)?; }
            }
            let _ = self.try_open_filter_row_trial(handle)?;
            return Ok(());
        }
        self.layer_edit(Edit::Working(working))
    }
    pub(super) fn active_alpha_lock_layer(&self) -> Option<u64> {
        if self.selection_masks.target().is_some() || self.document_idle_reason().is_some() {
            return None;
        }
        let doc = self.engine.document();
        let id = doc.working.occurrence?;
        let row = doc.scene().occurrence(id)?;
        (row.kind() == LayerKind::Paint && !doc.is_locked(id)).then(|| occurrence_token(id))
    }
    pub(super) fn active_partial_lock_layer(&self, kind: layer_core::LayerLock) -> Option<(u64, bool)> {
        if self.selection_masks.target().is_some() || self.document_idle_reason().is_some() {
            return None;
        }
        let doc = self.engine.document();
        let id = doc.working.occurrence?;
        let row = doc.scene().occurrence(id)?;
        let applicable = match kind {
            layer_core::LayerLock::Position => row.positioned(),
            layer_core::LayerLock::Pixels => row.kind() == LayerKind::Paint,
            layer_core::LayerLock::Editing => true,
        };
        let parent_locked = doc.scene().parent(id).is_some_and(|p| doc.is_locked(p));
        (applicable && !parent_locked).then(|| (
            occurrence_token(id),
            if kind == layer_core::LayerLock::Position { row.position_locked } else { row.pixels_locked },
        ))
    }
    fn set_layer_lock(&mut self, id: u64, kind: layer_core::LayerLock, value: bool) -> Result<(), String> {
        let doc = self.engine.document();
        let handle = occurrence_handle(id)?;
        let targets = self.bulk_row_targets(handle);
        let applicable = |o: &Occurrence| match kind {
            layer_core::LayerLock::Editing => true,
            layer_core::LayerLock::Position => o.positioned(),
            layer_core::LayerLock::Pixels => o.kind() == LayerKind::Paint,
        };
        if targets.len() == 1 && !doc.scene().occurrence(handle).is_some_and(applicable) {
            return Err(if kind == layer_core::LayerLock::Pixels { "Lock pixels needs a paint layer" } else { "This layer cannot lock position" }.into());
        }
        let target_set: BTreeSet<_> = targets.iter().copied().collect();
        for &target in &targets {
            let Some(layer) = doc.scene().occurrence(target) else { return Err("Unknown layer".into()); };
            if !applicable(layer) { continue; }
            let mut parent = doc.scene().parent(target);
            while let Some(p) = parent {
                if doc.scene().occurrence(p).is_some_and(|o| o.locked) && (kind != layer_core::LayerLock::Editing || value || !target_set.contains(&p)) {
                    return Err("This layer is protected".into());
                }
                parent = doc.scene().parent(p);
            }
        }
        let edits: Vec<_> = targets.iter().filter_map(|&target| {
            let mut layer = match doc.scene().occurrence(target) { Some(l) => l.clone(), None => return Some(Err("Unknown layer".into())) };
            if !applicable(&layer) { return None; }
            let field = match kind {
                layer_core::LayerLock::Editing => &mut layer.locked,
                layer_core::LayerLock::Position => &mut layer.position_locked,
                layer_core::LayerLock::Pixels => &mut layer.pixels_locked,
            };
            if *field == value { return None; }
            *field = value;
            Some(self.occurrence_change(target, layer))
        }).collect::<Result<_, String>>()?;
        if !edits.is_empty() { self.layer_edit(Edit::Batch(edits))?; }
        Ok(())
    }
    pub(super) fn active_clip_action(&self) -> Option<LayerAction> {
        if self.selection_masks.target().is_some() || self.document_idle_reason().is_some() {
            return None;
        }
        let doc = self.engine.document();
        let id = doc.working.occurrence?;
        let action = crate::layer_relationships::attachment_control(doc, Some(id), self.localization()).action?;
        let LayerAction::Clip { value, .. } = action else { return None };
        doc.attachment_edit(id, value, false).is_ok().then_some(action)
    }
    pub(super) fn adjacent_layer_row(&self, above: bool) -> Option<u64> {
        if self.document_idle_reason().is_some() {
            return None;
        }
        let current = match self.selection_masks.target() {
            Some(layer_core::SelectionTarget::Current) => self.state.layers.iter().position(|row| row.quick_mask),
            Some(layer_core::SelectionTarget::Saved(id)) => {
                let token = occurrence_token(id);
                self.state.layers.iter().position(|row| row.id == token)
            }
            None => self.state.layers.iter().position(|row| row.editing),
        }?;
        let target = if above { current.checked_sub(1)? } else { current + 1 };
        self.state.layers.get(target).map(|row| row.id)
    }
    pub(super) fn occurrence_change(&self, id: OccurrenceHandle, value: Occurrence) -> Result<Edit, String> {
        Ok(Edit::Occurrence(RecordChange::replace(&self.engine.document().artwork.occurrences, id, Some(value))?))
    }
    fn visibility_edit(&self, values: impl IntoIterator<Item = (OccurrenceHandle, bool)>) -> Result<Edit, String> {
        let doc = self.engine.document();
        let mut working = doc.working.clone();
        let mut edits = Vec::new();
        for (id, visible) in values {
            let mut occurrence = doc.scene().occurrence(id).ok_or("Unknown layer")?.clone();
            if matches!(occurrence.content, OccurrenceContent::Selection(_)) {
                working.selection_overlays.visibility.insert(id, visible);
                continue;
            }
            working.solo_visibility = None;
            if occurrence.visible != visible {
                occurrence.visible = visible;
                edits.push(self.occurrence_change(id, occurrence)?);
            }
        }
        edits.push(Edit::Working(working));
        Ok(Edit::Batch(edits))
    }
    fn restore_visibility_sweep(&mut self, sweep: VisibilitySweep) -> Result<(), String> {
        if sweep.before.is_empty() { return Ok(()); }
        let Edit::Batch(mut edits) = self.visibility_edit(sweep.before)? else { unreachable!() };
        let Some(Edit::Working(working)) = edits.last_mut() else { unreachable!() };
        working.solo_visibility = sweep.solo;
        self.engine.preview_edit(Edit::Batch(edits)).map_err(error)
    }
    pub(super) fn cancel_visibility_sweep(&mut self) -> Result<bool, String> {
        let Some(sweep) = self.layer_interaction.visibility_sweep.take() else { return Ok(false); };
        self.restore_visibility_sweep(sweep)?;
        Ok(true)
    }
    fn visibility_sweep(&mut self, phase: ContactPhase, id: Option<u64>, value: bool) -> Result<(), String> {
        match phase {
            ContactPhase::Cancel => { self.cancel_visibility_sweep()?; }
            ContactPhase::Down => {
                self.cancel_visibility_sweep()?;
                let solo = self.engine.document().working.solo_visibility.clone();
                self.layer_interaction.visibility_sweep = Some(VisibilitySweep { value, solo, before: Vec::new() });
                if id.is_some() { self.visibility_sweep(ContactPhase::Move, id, value)?; }
            }
            ContactPhase::Move => {
                let (Some(id), Some(target)) = (id.filter(|&id| id != 0), self.layer_interaction.visibility_sweep.as_ref().map(|s| s.value)) else { return Ok(()); };
                let handle = occurrence_handle(id)?;
                let doc = self.engine.document();
                if doc.scene().occurrence(handle).is_none() { return Ok(()); }
                let old = doc.effective_visibility(handle);
                let sweep = self.layer_interaction.visibility_sweep.as_mut().unwrap();
                if !sweep.before.iter().any(|(h, _)| *h == handle) {
                    sweep.before.push((handle, old));
                    self.engine.preview_edit(self.visibility_edit([(handle, target)])?).map_err(error)?;
                }
            }
            ContactPhase::Up => {
                if id.is_some() { self.visibility_sweep(ContactPhase::Move, id, value)?; }
                let Some(sweep) = self.layer_interaction.visibility_sweep.take() else { return Ok(()); };
                let targets: Vec<_> = sweep.before.iter().map(|(h, _)| (*h, sweep.value)).collect();
                self.restore_visibility_sweep(sweep)?;
                if !targets.is_empty() { self.layer_edit(self.visibility_edit(targets)?)?; }
            }
        }
        Ok(())
    }
    fn layer_deletion_ids(&self, selected: &BTreeSet<OccurrenceHandle>) -> Vec<OccurrenceHandle> {
        let doc = self.engine.document();
        let mut ids = selected.clone();
        for &id in selected.intersection(&self.layer_interaction.collapsed) {
            ids.extend(doc.scene().descendants(id));
        }
        ids.into_iter().collect()
    }
    pub(super) fn can_delete_layer_rows(&self, selected: &BTreeSet<OccurrenceHandle>) -> bool {
        self.engine.document().can_delete_layers(&self.layer_deletion_ids(selected))
    }
    pub(super) fn layer_deletion_edit(&self, selected: &BTreeSet<OccurrenceHandle>) -> Result<Edit, layer_core::DocumentError> {
        self.engine.document().delete_layers_edit(&self.layer_deletion_ids(selected))
    }
    pub(crate) fn can_step_layer(&self, raise: bool) -> bool {
        let doc = self.engine.document();
        let scene = doc.scene();
        let roots = doc.layer_roots(self.selected_layers());
        let Some(&first) = roots.first() else { return false };
        let parent = scene.parent(first);
        if roots.iter().any(|id| scene.parent(*id) != parent) {
            return false;
        }
        let moving = doc.relationship_roots(&roots);
        let siblings = scene.children(parent);
        let Some(at) = siblings.iter().position(|id| moving.contains(id)) else { return false };
        let Some(end) = siblings.iter().rposition(|id| moving.contains(id)) else { return false };
        let Some(&target) = (if raise {
            at.checked_sub(1).and_then(|at| siblings.get(at))
        } else {
            siblings.get(end + 1)
        })
        .filter(|&&id| Some(id) != doc.bottom_paper()) else {
            return false;
        };
        let plain_leaf = |id: OccurrenceHandle| {
            scene.occurrence(id).is_some_and(|o| {
                o.is_artwork()
                    && o.attachment == Attachment::None
                    && !matches!(o.content, OccurrenceContent::Stack(_) | OccurrenceContent::Effect(_))
            }) && scene.attached_effects(id).is_empty()
                && scene.clipped(id).is_empty()
                && !layer_core::paper::is_paper_layer(scene, id)
        };
        if !parent.is_some_and(|p| doc.is_locked(p))
            && plain_leaf(target)
            && moving.len() == roots.len()
            && roots.iter().all(|&id| !doc.is_locked(id) && plain_leaf(id))
        {
            return true;
        }
        self.layer_step_edit(raise).is_ok()
    }
    pub(crate) fn layer_step_edit(&self, raise: bool) -> Result<Edit, layer_core::DocumentError> {
        use layer_core::DocumentError::InvalidLayerOperation;
        let doc = self.engine.document();
        let roots = doc.layer_roots(self.selected_layers());
        let first = *roots.first().ok_or(InvalidLayerOperation("Select layers first"))?;
        let parent = doc.scene().parent(first);
        if roots.iter().any(|id| doc.scene().parent(*id) != parent) { return Err(InvalidLayerOperation("Select layers in the same group")); }
        let moving = doc.relationship_roots(&roots);
        let siblings = doc.scene().children(parent);
        let at = siblings.iter().position(|id| moving.contains(id)).unwrap();
        let end = siblings.iter().rposition(|id| moving.contains(id)).unwrap();
        let target = if raise { at.checked_sub(1).and_then(|at| siblings.get(at)) } else { siblings.get(end + 1) }
            .filter(|&&id| Some(id) != doc.bottom_paper()).ok_or(InvalidLayerOperation("Invalid layer position"))?;
        doc.drop_layers_edit(&roots, *target, if raise { LayerDropPosition::Above } else { LayerDropPosition::Below })
            .map(|plan| plan.edit)
    }
    fn layer_reparent_edit(&self, id: u64, parent: Option<u64>, index: u32) -> Result<Option<Edit>, String> {
        let doc = self.engine.document();
        let edit = doc.reparent_occurrence_edit(occurrence_handle(id)?, parent.map(occurrence_handle).transpose()?, index as usize).map_err(error)?;
        let mut probe = doc.without_path_selection();
        probe.apply(edit.clone()).map_err(error)?;
        Ok((probe.artwork != doc.artwork).then_some(edit))
    }
    fn layer_drop_edit(&self,id:u64,target:u64,fraction:f32,surface:LayerDropSurface)->Result<Option<(Edit,LayerDropHint)>,String> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction){return Err("Invalid layer drop position".into());}
        let fraction = LayerDropBand::at(fraction).fraction();
        let doc=self.engine.document();let scene=doc.scene();let handle=occurrence_handle(id)?;let target=occurrence_handle(target)?;
        let row=scene.occurrence(target).ok_or("Unknown destination")?;
        let attach=surface==LayerDropSurface::Thumbnail&&scene.effect(handle).is_some_and(|e|e.program.kind==layer_core::EffectKind::Adjustment);
        let position=if attach {LayerDropPosition::Attach}else if row.kind()==LayerKind::Group&&(0.25..0.75).contains(&fraction){LayerDropPosition::Into}else if fraction<0.5{LayerDropPosition::Above}else{LayerDropPosition::Below};
        let roots = if self.selected_layers().contains(&handle) { doc.layer_roots(self.selected_layers()) } else { vec![handle] };
        let position = if position == LayerDropPosition::Attach && roots.iter().any(|id| !scene.effect(*id).is_some_and(|effect| effect.program.kind == layer_core::EffectKind::Adjustment)) {
            if fraction < 0.5 { LayerDropPosition::Above } else { LayerDropPosition::Below }
        } else { position };
        let plan=doc.drop_layers_edit(&roots,target,position).map_err(error)?;
        let mut probe=doc.without_path_selection();probe.apply(plan.edit.clone()).map_err(error)?;
        let effect_owner=probe.scene().effect_owner(handle).filter(|owner|roots.iter().all(|id|probe.scene().effect_owner(*id)==Some(*owner))).map(occurrence_token);
        Ok((probe.artwork!=doc.artwork).then_some((plan.edit,LayerDropHint{target:occurrence_token(plan.target),position:plan.position,effect_owner})))
    }
    pub fn layer_drop_preview(&self,id:u64,target:u64,fraction:f32,surface:LayerDropSurface)->Option<LayerDropHint> {
        self.layer_drop_edit(id,target,fraction,surface).ok().flatten().map(|(_,hint)|hint)
    }
    /// Shared external-image feedback, independent of a dragged internal layer.
    pub fn image_placement_context(
        &self,
        screen: Option<Point>,
        destination: Option<ImageLayerDestination>,
    ) -> Result<ImagePlacementContext, String> {
        self.require_document_idle()?;
        if !self.pasting_new_image() { self.image_layer_destination(destination)?; }
        Ok(ImagePlacementContext {
            epoch: self.state.document_file.epoch,
            revision: self.engine.document().revision,
            target: self.engine.document().active_target(),
            center: screen.map(|p| self.state.camera.input_transform().map(p)),
            destination,
        })
    }
    pub fn validate_image_placement(&self, context: &ImagePlacementContext) -> Result<(), String> {
        self.require_document_idle()?;
        if self.state.document_file.epoch != context.epoch
            || self.engine.document().revision != context.revision
            || self.engine.document().active_target() != context.target
        {
            return Err("The document or selected layer changed while importing; try again".into());
        }
        if !self.pasting_new_image() { self.image_layer_destination(context.destination)?; }
        Ok(())
    }
    pub fn image_layer_drop_hint(&self, target: u64, fraction: f32) -> Option<LayerDropPosition> {
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction)
            || !self.engine.backend().supports_tiled_sources()
        { return None; }
        let handle = occurrence_handle(target).ok()?;
        let row = self.engine.document().scene().occurrence(handle)?;
        let position = image_drop_position(row.kind() == LayerKind::Group, self.engine.document().bottom_paper() == Some(handle), fraction);
        self.image_layer_destination(Some(ImageLayerDestination { target: handle, position })).ok()?;
        Some(position)
    }
    pub(super) fn image_layer_destination(&self, destination: Option<ImageLayerDestination>) -> Result<(usize, Option<OccurrenceHandle>), String> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let Some(id) = destination.map(|d| d.target).or(doc.working.occurrence) else { return Ok((0, None)); };
        let row = scene.occurrence(id).ok_or("The destination layer was removed")?;
        let position = destination.map_or(if row.kind() == LayerKind::Group { LayerDropPosition::Into } else { LayerDropPosition::Above }, |d| d.position);
        if position==LayerDropPosition::Attach{return Err("Images can be inserted into a group".into());}
        let parent = if position == LayerDropPosition::Into {
            if row.kind() != LayerKind::Group { return Err("Images can be inserted into a group".into()); }
            Some(id)
        } else { scene.parent(id) };
        if parent.is_some_and(|id| doc.is_locked(id)) { return Err("The destination group is locked".into()); }
        let siblings = scene.children(parent);
        let mut index = if position == LayerDropPosition::Into { 0 }
            else { siblings.iter().position(|h| *h == id).ok_or("Unknown destination")? + usize::from(position == LayerDropPosition::Below) };
        if destination.is_none() && position == LayerDropPosition::Above {
            while index > 0 && scene.occurrence(siblings[index - 1]).is_some_and(|l| l.attachment != Attachment::None) { index -= 1; }
        }
        index = doc.content_insertion(parent, index).0;
        Ok((index, parent))
    }
    pub(super) fn reference_action_removes(&self) -> bool {
        let doc = self.engine.document();
        self.selected_layers().len() == 1 && doc.working.occurrence.is_some_and(|id|
            self.selected_layers().contains(&id) && doc.scene().occurrence(id).is_some_and(|l| l.reference))
    }
    pub(super) fn set_references(&mut self, references: BTreeSet<OccurrenceHandle>) -> Result<(), String> {
        let doc = self.engine.document();
        for id in &references {
            if !doc.scene().occurrence(*id).is_some_and(|l| matches!(l.kind(), LayerKind::Paint | LayerKind::Object | LayerKind::Group)) {
                return Err("Choose a paint layer, object layer or group as a reference".into());
            }
        }
        let edits = doc.scene().order().iter().filter_map(|id| {
            let mut occurrence = doc.scene().occurrence(*id)?.clone();
            let reference = references.contains(id);
            if occurrence.reference == reference { return None; }
            occurrence.reference = reference;
            Some(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, *id, Some(occurrence)).expect("placed occurrence")))
        }).collect::<Vec<_>>();
        if edits.is_empty() { return Ok(()); }
        self.layer_edit(Edit::Batch(edits))
    }
    pub(super) fn reference_selection(&self) -> BTreeSet<OccurrenceHandle> {
        self.selected_layers().iter().copied().filter(|id|
            self.engine.document().scene().occurrence(*id).is_some_and(|l| matches!(l.kind(), LayerKind::Paint | LayerKind::Object | LayerKind::Group))).collect()
    }
    /// The host decodes/validates source color off-thread. Retain those original
    /// samples at their own depth/profile; rendering converts into this document
    /// only when a working tile is needed. Import itself never rasterizes pixels.
    pub fn import_layer_source(
        &mut self,
        name: &str,
        source: layer_core::color::source::SourceImage,
    ) -> Result<(), String> {
        self.require_painting()?;
        self.import_sources(vec![(name.into(), source)], Default::default())
    }
    /// Prepared photo placement. The supplied center is captured in document
    /// pixels at drop time; menu/clipboard imports default to the canvas center.
    pub fn place_layer_source(
        &mut self,
        name: &str,
        source: layer_core::color::source::SourceImage,
        center: Option<Point>,
    ) -> Result<(), String> {
        self.place_layer_sources(vec![(name.into(), source)], center, None)
    }
    pub fn place_layer_sources(
        &mut self,
        sources: impl Into<crate::PreparedImages>,
        center: Option<Point>,
        destination: Option<ImageLayerDestination>,
    ) -> Result<(), String> {
        self.require_painting()?;
        self.place_image_objects(sources, center, destination, true, true)
    }
    pub(super) fn import_sources(
        &mut self,
        sources: Vec<(String, layer_core::color::source::SourceImage)>,
        limits: layer_core::ProjectLimits,
    ) -> Result<(), String> {
        self.require_document_idle()?;
        if !self.engine.backend().supports_tiled_sources() {
            return Err("This renderer does not support tiled photo layers".into());
        }
        if sources.is_empty() { return Err("Choose at least one image".into()); }
        let (index, parent) = self.image_layer_destination(None)?;
        let doc = self.engine.document();
        let stack_handle = match parent {
            Some(id) => match doc.scene().occurrence(id).ok_or("Unknown group")?.content { OccurrenceContent::Stack(h) => h, _ => return Err("Choose a group".into()) },
            None => doc.composition().result,
        };
        let mut artwork = doc.artwork.clone();
        let mut stack = artwork.stacks.get(stack_handle).ok_or("Unknown stack")?.clone();
        let mut edits = Vec::with_capacity(sources.len() * 2 + 2);
        let mut ids = Vec::with_capacity(sources.len());
        for (offset, (name, source)) in sources.into_iter().enumerate() {
            source.validate()?;
            if name.trim().is_empty() || name.chars().count() > layer_core::MAX_NAME_CHARS || name.chars().any(char::is_control) {
                return Err("Use an image name with 1 to 128 characters".into());
            }
            let paint = RecordChange::insert(&artwork.paint, PaintSource { domain: std::array::from_fn(|axis| doc.composition().size[axis].max(source.extent[axis])), raster: Default::default(), base: Some(layer_core::authored::PaintBase::new(Arc::new(source).into())), operations: Arc::default() });
            let occurrence = Occurrence::new(OccurrenceContent::Paint(paint.handle), name);
            artwork.paint.change(paint.handle, paint.id, paint.value.clone())?;
            let occurrence = RecordChange::insert(&artwork.occurrences, occurrence);
            artwork.occurrences.change(occurrence.handle, occurrence.id, occurrence.value.clone())?;
            stack.entries.insert(index + offset, occurrence.handle);
            ids.push(occurrence.handle);
            edits.extend([Edit::Paint(paint), Edit::Occurrence(occurrence)]);
        }
        edits.push(Edit::Stack(RecordChange::replace(&artwork.stacks, stack_handle, Some(stack))?));
        let mut working = doc.working.clone();
        working.occurrence = Some(ids[0]);
        working.layer_selection = ids.iter().copied().collect();
        working.layer_anchor = Some(ids[0]);
        working.target = match artwork.occurrences.get(ids[0]).unwrap().content { OccurrenceContent::Paint(h) => Some(SourceTarget::Paint(h)), _ => unreachable!() };
        working.inspect_mask = None;
        edits.push(Edit::Working(working));
        let edit = Edit::Batch(edits);
        self.source_edit_candidates(&edit, limits)?;
        self.layer_edit(edit)?;
        self.end_finger_object_hold();
        self.refresh_document();
        self.refresh_commands();
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn layer_edit(&mut self, edit: Edit) -> Result<(), String> {
        self.layer_edit_with(edit, Vec::new())
    }
    fn run_layer_edit(&mut self, run: impl FnOnce(&mut CanvasEngine<R>) -> Result<(), layer_core::DocumentError>) -> Result<(), String> {
        if self.operation.placing() || self.objects.placing() {
            return Err(self.localization().text(MessageId::COMMANDS_APPLY_OR_CANCEL_THE_TRANSFORM_FIRST).to_string());
        }
        if self.balloons.prop_preview.is_some() { self.cancel_balloon_prop_preview(); }
        let previous = self.engine.document().working.selection.clone();
        run(&mut self.engine).map_err(error)?;
        if previous.is_some() && self.engine.document().working.selection.is_none() { self.selection_masks.reselect = previous; }
        Ok(())
    }
    pub(super) fn layer_changed_edit(&mut self, edit: Edit) -> Result<(), String> {
        self.run_layer_edit(|engine| engine.apply_changed_edit(edit))
    }
    /// Apply `edit` and run `operations` on its result as one undo step.
    pub(super) fn layer_edit_with(&mut self, edit: Edit, operations: Vec<(SourceTarget, layer_core::RasterOperation)>) -> Result<(), String> {
        self.layer_edit_reserved(edit, operations, None)
    }
    pub(super) fn layer_edit_reserved(&mut self, edit: Edit, operations: Vec<(SourceTarget, layer_core::RasterOperation)>,
        reservation: Option<layer_core::MemoryReservation>) -> Result<(), String> {
        self.run_layer_edit(|engine| match (operations.is_empty(), reservation) {
            (true, Some(reservation)) => engine.apply_reserved_edit(edit, reservation),
            (true, None) => engine.apply_edit(edit),
            (false, Some(reservation)) => engine.insert_with_operations_reserved(vec![edit], operations, None, reservation),
            (false, None) => engine.insert_with_operations(vec![edit], operations, None),
        })
    }
    pub(super) fn bulk_row_targets(&self, handle: OccurrenceHandle) -> Vec<OccurrenceHandle> {
        let selected = self.selected_layers();
        if selected.len() > 1 && selected.contains(&handle) {
            self.engine.document().scene().order().iter().copied().filter(|h| selected.contains(h)).collect()
        } else { vec![handle] }
    }
    pub(super) fn opacity_targets(&self, handle: OccurrenceHandle) -> Result<Vec<OccurrenceHandle>, String> {
        let doc = self.engine.document();
        let targets = self.bulk_row_targets(handle);
        if targets.len() == 1 && doc.scene().occurrence(handle).ok_or("Unknown layer")?.kind() == LayerKind::Selection {
            return Err("Selection layers have coverage, not artwork opacity".into());
        }
        let targets: Vec<_> = targets.into_iter()
            .filter(|h| doc.scene().occurrence(*h).is_some_and(|o| o.kind() != LayerKind::Selection)).collect();
        if targets.iter().any(|h| doc.is_locked(*h)) { return Err("This layer is locked".into()); }
        Ok(targets)
    }
    pub(super) fn set_layer_opacity(
        &mut self,
        id: Option<u64>,
        opacity: f32,
    ) -> Result<Vec<OccurrenceHandle>, String> {
        NumericControl::percent().validate(opacity, MessageId::TOOL_SETTING_OPACITY).map_err(|reason| reason.message(self.localization()))?;
        if id.is_none() && self.selection_masks.quick() {
            return Err("Return to artwork before changing layer opacity".into());
        }
        let id = id.map(occurrence_handle).transpose()?.or(self.engine.document().working.occurrence).ok_or("Unknown layer")?;
        let targets = self.opacity_targets(id)?;
        if targets.len() == 1 && self.effect_gesture.is_none() {
            self.engine.set_layer_opacity(targets[0], opacity).map_err(error)?;
            return Ok(targets);
        }
        let doc = self.engine.document();
        let edits: Vec<_> = targets.iter().filter_map(|&handle| {
            let mut occurrence = doc.scene().occurrence(handle)?.clone();
            if occurrence.opacity == opacity { return None; }
            occurrence.opacity = opacity;
            Some(self.occurrence_change(handle, occurrence))
        }).collect::<Result<_, _>>()?;
        self.edit_layer_property(edits)?;
        Ok(targets)
    }
    fn edit_layer_property(&mut self, edits: Vec<Edit>) -> Result<(), String> {
        if edits.is_empty() { return Ok(()); }
        let edit = Edit::Batch(edits);
        if self.effect_gesture.is_some() { self.engine.preview_edit(edit).map_err(error) } else { self.layer_edit(edit) }
    }
    pub(super) fn set_color_reduction(&mut self, handle: OccurrenceHandle, reduction: Option<layer_core::color::ColorReduction>) -> Result<(), String> {
        let mut layer = self.editable_layer(occurrence_token(handle))?;
        if layer.color_reduction == reduction { return Ok(()); }
        layer.color_reduction = reduction;
        self.edit_layer_property(vec![self.occurrence_change(handle, layer)?])
    }
    pub(super) fn copied_mask_use(&self, handle: OccurrenceHandle) -> Result<layer_core::authored::MaskUse, String> {
        let (snapshot, origin) = self.layer_interaction.clipboard_mask.as_ref().ok_or_else(||
            self.localization().text(MessageId::COMMANDS_COPY_A_LAYER_MASK_FIRST).to_string())?;
        let scene = self.engine.document().scene();
        let owner = scene.occurrence(handle).ok_or("Unknown layer")?;
        let mut mask = snapshot.use_.clone();
        let frame = if mask.linked && owner.positioned() { scene.layer_origin(Some(handle)) } else { scene.layer_origin(scene.parent(handle)) };
        mask.offset = layer_core::offsets::checked_sub(*origin, frame).ok_or("A layer offset exceeds the editor's range")?;
        mask.validate().map_err(error)?;
        Ok(mask)
    }

    pub(super) fn editable_layer(&self, id: u64) -> Result<Occurrence, String> {
        let id = occurrence_handle(id)?;
        let layer = self.engine.document().scene().occurrence(id).ok_or("Unknown layer")?;
        if self.engine.document().is_locked(id) { return Err("This layer is locked".into()); }
        Ok(layer.clone())
    }
    pub(super) fn new_paint_layer_under(&mut self) -> Result<(), String> { self.new_layer(NewContent::Paint, NewPlacement::Under) }
    pub(super) fn new_layer_insertion(&self,placement:NewPlacement)->Result<(Option<OccurrenceHandle>,StackHandle,usize,[i64;2]),String> {
        let doc=self.engine.document();let scene=doc.scene();let active=doc.working.occurrence;
        let parent = active.and_then(|h| if placement == NewPlacement::Above && scene.occurrence(h).is_some_and(|l| l.kind() == LayerKind::Group) { Some(h) } else { scene.parent(h) });
        if parent.is_some_and(|p| doc.is_locked(p)) { return Err("The destination group is locked".into()); }
        let stack_handle = match parent { Some(h) => match scene.occurrence(h).unwrap().content { OccurrenceContent::Stack(h) => h, _ => unreachable!() }, None => doc.composition().result };
        let stack = doc.artwork.stacks.get(stack_handle).ok_or("Unknown stack")?;
        let index = active.and_then(|h| match placement {
            NewPlacement::Below => {
                let base = if scene.occurrence(h).is_some_and(|o| o.attachment == Attachment::Clip) { doc.clipping_base(h).unwrap_or(h) } else { h };
                stack.entries.iter().position(|id| *id == base).map(|index| index + 1)
            }
            NewPlacement::Under => stack.entries.iter().position(|id| *id == h).map(|index| index + 1),
            NewPlacement::Clipped => stack.entries.iter().position(|id| *id == scene.attached_effects(h).last().copied().unwrap_or(h)),
            NewPlacement::Above => stack.entries.iter().position(|id| *id == doc.clipping_stack_top(h).unwrap_or(h)),
        }).unwrap_or(0);
        Ok((parent,stack_handle,index,scene.layer_origin(parent).map(|v|-v)))
    }
    fn new_layer(&mut self, kind: NewContent, placement: NewPlacement) -> Result<(), String> {
        self.return_to_artwork()?;
        let doc = self.engine.document();
        let mut edits = Vec::new();
        let (content, name) = match kind {
            NewContent::Group => {
                let change = RecordChange::insert(&doc.artwork.stacks, Stack::default());
                let content = OccurrenceContent::Stack(change.handle); edits.push(Edit::Stack(change)); (content, MessageId::DOCUMENTS_GROUP_NAME)
            }
            NewContent::Paint => {
                let change = RecordChange::insert(&doc.artwork.paint, PaintSource { domain: doc.composition().size, raster: Default::default(), base: None, operations: Arc::default() });
                let content = OccurrenceContent::Paint(change.handle); edits.push(Edit::Paint(change)); (content, MessageId::DOCUMENTS_LAYER_NAME)
            }
            NewContent::Vector => {
                let change = RecordChange::insert(&doc.artwork.vectors, layer_core::authored::vector::VectorObject::default());
                let content = OccurrenceContent::Vector(change.handle); edits.push(Edit::Vector(change)); (content, MessageId::DOCUMENTS_VECTOR_LAYER_NAME)
            }
        };
        let id = doc.artwork.occurrences.next_handle();
        let number = match kind {
            NewContent::Vector => (1u64..)
                .find(|&n| {
                    let candidate = self.numbered_document_name(name, n);
                    !doc.artwork.occurrences.iter().any(|(_, _, occurrence)| occurrence.name.as_ref() == candidate)
                })
                .unwrap_or_else(|| occurrence_token(id)),
            _ => occurrence_token(id),
        };
        let mut layer = Occurrence::new(content, self.numbered_document_name(name, number));
        if kind == NewContent::Group { layer.blend = self.new_group_blend(); }
        self.insert_new_layer(layer, edits, placement).map(|_| ())
    }
    pub(super) fn new_vector_layer(&mut self, object: layer_core::authored::vector::VectorObject, name: String) -> Result<OccurrenceHandle, String> {
        self.return_to_artwork()?;
        let change = RecordChange::insert(&self.engine.document().artwork.vectors, object);
        self.insert_new_layer(Occurrence::new(OccurrenceContent::Vector(change.handle), name), vec![Edit::Vector(change)], NewPlacement::Above)
    }
    fn insert_new_layer(&mut self, mut layer: Occurrence, mut edits: Vec<Edit>, placement: NewPlacement) -> Result<OccurrenceHandle, String> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let active = doc.working.occurrence;
        let clipped = placement == NewPlacement::Clipped;
        let under_clip = placement == NewPlacement::Under && active.and_then(|h| scene.occurrence(h)).is_some_and(|o| o.attachment == Attachment::Clip);
        if clipped && !active.is_some_and(|h| scene.eligible_target(h)) {
            return Err("Choose a paint layer, object layer or isolated group to clip to".into());
        }
        let (parent,stack_handle,index,_)=self.new_layer_insertion(placement)?;
        let mut stack=doc.artwork.stacks.get(stack_handle).unwrap().clone();
        let id = doc.artwork.occurrences.next_handle();
        layer.attachment = if clipped || under_clip { Attachment::Clip } else { Attachment::None };
        let mut working = doc.working.clone();
        working.occurrence = Some(id); working.target = match layer.content { OccurrenceContent::Paint(h) => Some(SourceTarget::Paint(h)), _ => None }; working.inspect_mask = None;
        working.layer_selection = BTreeSet::from([id]); working.layer_anchor = Some(id);
        stack.entries.insert(index, id);
        edits.extend([Edit::Occurrence(RecordChange::insert(&doc.artwork.occurrences, layer)), Edit::Stack(RecordChange::replace(&doc.artwork.stacks, stack_handle, Some(stack))?), Edit::Working(working)]);
        self.layer_edit(Edit::Batch(edits))?;
        if let Some(parent) = parent { self.layer_interaction.collapsed.remove(&parent); }
        Ok(id)
    }
    pub(super) fn layer_action(&mut self, action: LayerAction) -> Result<(), String> {
        if self.selection_masks.quick() {
            match action {
                LayerAction::Visibility { id: 0, value } => { self.selection_masks.quick_visible = value; return Ok(()); }
                LayerAction::Select { id: 0, .. } | LayerAction::SelectContent { id: 0 } | LayerAction::SelectRow { id: 0, .. } | LayerAction::Context { id: 0, .. } | LayerAction::ToggleSelection { id: 0 } | LayerAction::Solo { id: 0 } => return Ok(()),
                LayerAction::Delete { id: 0 } | LayerAction::DeleteSelected => return self.return_to_artwork(),
                _ => (),
            }
        }
        if self.selection_masks.target().is_some() && matches!(action,
            LayerAction::Clear {..}|LayerAction::FillSelection|LayerAction::ApplyMask {..}|LayerAction::AddMask {..}|LayerAction::PasteMask {..}|LayerAction::MaskSelection {..}|LayerAction::ClearMask {..}|LayerAction::InvertMask {..}|LayerAction::RasterizeSource {..}|LayerAction::RepairSourceProfile {..}) {
            return Err("Return to artwork before changing artwork pixels or layer masks".into());
        }
        if self.selection_masks.quick() && matches!(action,LayerAction::Delete {..}|LayerAction::DeleteSelected) {return Err("Return to artwork before deleting artwork layers".into());}

        if (self.operation.placing() || self.objects.placing()) && !matches!(action, LayerAction::Tool { .. }) {
            return Err(self.localization().text(MessageId::COMMANDS_APPLY_OR_CANCEL_THE_TRANSFORM_FIRST).to_string());
        }
        let hide_selection = matches!(action, LayerAction::MaskSelection { hide: true, .. });
        let action = if let LayerAction::MaskSelection { id, .. } = action {
            if self.engine.document().working.selection.is_none() {
                return Err("Make a selection first".into());
            }
            LayerAction::AddMask { id, replace: true }
        } else {
            action
        };
        if let LayerAction::AddMask { id, .. } | LayerAction::PasteMask { id } = action
            && layer_core::paper::is_paper_layer(self.engine.document().scene(), occurrence_handle(id)?) {
            return Err(self.localization().text(MessageId::COMMANDS_PAPER_CANNOT_HAVE_A_MASK).to_string());
        }
        match action {
            LayerAction::CloseOpacity { .. } => self.state.layer_tools.opacity_popup = None,
            LayerAction::RasterizeSource { id } => self.request_source_edit(SourceUse::Paint(occurrence_handle(id)?), DocumentRequest::RasterizeSource { layer: id })?,
            LayerAction::RepairSourceProfile { id } => self.request_source_edit(SourceUse::from_token(id)?, DocumentRequest::RepairSourceProfile { layer: id })?,
            LayerAction::Visibility { id, value } => {
                self.layer_edit(self.visibility_edit([(occurrence_handle(id)?, value)])?)?;
            }
            LayerAction::VisibilitySweep { phase, id, value } => {
                self.visibility_sweep(phase, id, value)?;
            }
            LayerAction::ShowParents { id } => {
                let doc = self.engine.document();
                let mut parent = Some(occurrence_handle(id)?);
                let mut values = Vec::new();
                while let Some(id) = parent {
                    values.push((id, true));
                    parent = doc.scene().parent(id);
                }
                self.layer_edit(self.visibility_edit(values)?)?;
            }
            LayerAction::ShowAll => {
                let values = self.engine.document().scene().order().iter().map(|id| (*id, true)).collect::<Vec<_>>();
                self.layer_edit(self.visibility_edit(values)?)?;
            }
            LayerAction::Context { id, mask } => {
                let selected = self.selected_layers().clone();
                let handle = occurrence_handle(id)?;
                if self.state.layer_tools.editing_layer.as_ref().is_none_or(|layer| layer.id != id || layer.mask_selected != mask) {
                    self.layer_action(LayerAction::Select { id, mask })?;
                }
                if selected.contains(&handle) { self.set_selected_layers(selected)?; }
                else { self.set_selected_layers(BTreeSet::from([handle]))?; }
            }
            LayerAction::BeginRename { id } => { self.editable_layer(id)?; self.state.layer_tools.rename_layer = Some(id); }
            LayerAction::CancelRename => self.state.layer_tools.rename_layer = None,
            LayerAction::SelectAllLayers { selected } => {
                let doc = self.engine.document();
                let checks = doc.ordered_layers().iter().copied()
                    .filter(|id| selected && !self.layer_interaction.hidden_by_group(doc, *id)).collect();
                self.set_selected_layers(checks)?;
            }
            LayerAction::GroupSelected => {
                let doc = self.engine.document();
                let roots = doc.layer_roots(self.selected_layers());
                let id = doc.artwork.occurrences.next_handle();
                let edit = doc.group_layers_edit(&roots, self.new_group_blend(), self.numbered_document_name(MessageId::DOCUMENTS_GROUP_NAME, occurrence_token(id))).map_err(error)?;
                let mut working = doc.working.clone();
                working.occurrence = Some(id); working.target = None; working.inspect_mask = None;
                working.layer_selection = BTreeSet::from([id]); working.layer_anchor = Some(id);
                self.layer_edit(Edit::Batch(vec![edit, Edit::Working(working)]))?;
            }
            LayerAction::Ungroup { id } => {
                let id = occurrence_handle(id)?;
                let doc = self.engine.document();
                let edit = doc.ungroup_layer_edit(id).map_err(error)?;
                self.layer_edit(edit)?;
                self.layer_interaction.collapsed.remove(&id);
            }
            LayerAction::LeaveVectorGroup => {
                self.leave_vector_group()?;
            }
            LayerAction::Flatten => self.bake(layer_core::MergeKind::Flatten)?,
            LayerAction::DeleteSelected => {
                self.layer_edit(self.layer_deletion_edit(self.selected_layers()).map_err(error)?)?;
            }
            LayerAction::CopyMask { id } => {
                let doc = self.engine.document();
                let (mask, source) = doc.scene().mask(occurrence_handle(id)?).ok_or("No mask")?;
                let snapshot = CoverageSnapshot { target: mask.source, source: source.clone(), selection: None, use_: mask.clone() };
                self.layer_interaction.clipboard_mask = Some((snapshot, doc.scene().target_origin(SourceTarget::Coverage(mask.source))));
            }
            LayerAction::PasteMask { id } => {
                let handle = occurrence_handle(id)?;
                let mut layer = self.editable_layer(id)?;
                let mask = self.copied_mask_use(handle)?;
                let (snapshot, _) = self.layer_interaction.clipboard_mask.as_ref().ok_or("Copy a mask first")?;
                let doc = self.engine.document();
                let source = RecordChange::insert(&doc.artwork.coverage, snapshot.source.clone());
                layer.mask = Some(layer_core::authored::MaskUse { source: source.handle, ..mask });
                let mut working = doc.working.clone();
                working.occurrence = Some(handle); working.target = Some(SourceTarget::Coverage(source.handle)); working.inspect_mask = None;
                working.layer_selection = BTreeSet::from([handle]); working.layer_anchor = Some(handle);
                let mut edits = vec![Edit::Coverage(source), self.occurrence_change(handle, layer)?, Edit::Working(working)];
                if let Some(previous) = doc.scene().occurrence(handle).and_then(|o| o.mask.as_ref())
                    && !doc.artwork.occurrences.iter().any(|(h, _, o)| h != handle && o.mask.as_ref().is_some_and(|mask| mask.source == previous.source)) {
                    edits.push(Edit::Coverage(RecordChange::remove(&doc.artwork.coverage, previous.source)?));
                }
                self.layer_edit(Edit::Batch(edits))?;
            }
            LayerAction::FillSelection => {
                let selection = self.engine.document().working.selection.clone().ok_or("Make a selection first")?;
                if self.refuse_object_content() { return Ok(()); }
                if let Some((lock, holder)) = self.engine.document().drawing_lock_holder() {
                    return Err(notices::lock_holder_text(self.engine.document(), lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
                }
                self.fill_selection(selection)?;
            }
            LayerAction::Drop { id, target, fraction, surface } => {
                if let Some((edit, hint)) = self.layer_drop_edit(id, target, fraction, surface)? {
                    self.layer_edit(edit)?;
                    if hint.position == LayerDropPosition::Into { self.layer_interaction.collapsed.remove(&occurrence_handle(hint.target)?); }
                }
            }
            LayerAction::New { group, clipped } => {
                if group && !clipped && self.selected_layers().len() > 1 {
                    return self.layer_action(LayerAction::GroupSelected);
                }
                self.new_layer(if group { NewContent::Group } else { NewContent::Paint }, if clipped { NewPlacement::Clipped } else { NewPlacement::Above })?;
            }
            LayerAction::NewVector => self.new_layer(NewContent::Vector, NewPlacement::Above)?,
            LayerAction::NewBelow => self.new_layer(NewContent::Paint, NewPlacement::Below)?,
            LayerAction::Select { id, mask } => {
                let handle = occurrence_handle(id)?;
                if self.engine.document().scene().occurrence(handle).is_some_and(|l| l.kind() == LayerKind::Selection) {
                    return self.begin_selection_mask(layer_core::SelectionTarget::Saved(handle));
                }
                self.return_to_artwork()?;
                self.state.layer_tools.rename_layer = None;
                let doc = self.engine.document();
                let layer = doc.scene().occurrence(handle).ok_or("Unknown layer")?;
                let mut working = doc.working.clone();
                working.occurrence = Some(handle);
                working.target = if mask { Some(SourceTarget::Coverage(layer.mask.as_ref().ok_or("No mask")?.source)) } else { doc.scene().source_target(handle) };
                working.inspect_mask = None;
                working.layer_selection = BTreeSet::from([handle]);
                working.layer_anchor = Some(handle);
                self.layer_edit(Edit::Working(working))?;
            }
            LayerAction::SelectContent { id } => {
                let handle = occurrence_handle(id)?;
                let working = &self.engine.document().working;
                if working.occurrence != Some(handle)
                    || matches!(working.target, Some(SourceTarget::Coverage(_)))
                    || working.layer_selection.len() != 1
                {
                    self.layer_action(LayerAction::Select { id, mask: false })?;
                }
                let visible = {
                    let doc = self.engine.document();
                    doc.scene().occurrence(handle).is_some()
                        && !self.layer_interaction.hidden_by_group(doc, handle)
                };
                if visible {
                    let _ = self.try_open_filter_row_trial(handle)?;
                }
                if layer_core::paper::is_paper_layer(self.engine.document().scene(), handle) {
                    self.refresh_document();
                    let view = self.property_view_for(id);
                    if let Some(control) = view.controls.iter().find(|control| matches!(control.kind, crate::PropertyKind::Color { .. })) {
                        let target = crate::PropertyColorTarget {
                            document_epoch: self.state.document_file.epoch,
                            property_epoch: view.epoch,
                            layer: id,
                            key: control.key.clone(),
                            trial_serial: self.filter_trial_serial_for(id),
                        };
                        self.open_property_color(target)?;
                    }
                }
            }
            LayerAction::SelectRow { id, extend, toggle } => self.select_layer_row(id, extend, toggle)?,
            LayerAction::SelectAdjacent { above } => {
                let Some(id) = self.adjacent_layer_row(above) else { return Ok(()); };
                self.layer_action(LayerAction::Select { id, mask: false })?;
            }
            LayerAction::ToggleActiveAlphaLock => {
                let id = self.active_alpha_lock_layer().ok_or("Alpha lock needs a paint layer")?;
                self.layer_action(LayerAction::ToggleAlphaLock { id })?;
            }
            LayerAction::ToggleActivePositionLock => {
                let (id, current) = self.active_partial_lock_layer(layer_core::LayerLock::Position).ok_or("This layer cannot lock position")?;
                self.set_layer_lock(id, layer_core::LayerLock::Position, !current)?;
            }
            LayerAction::ToggleActivePixelsLock => {
                let (id, current) = self.active_partial_lock_layer(layer_core::LayerLock::Pixels).ok_or("Lock pixels needs a paint layer")?;
                self.set_layer_lock(id, layer_core::LayerLock::Pixels, !current)?;
            }
            LayerAction::ToggleActiveClip => {
                let action = self.active_clip_action().ok_or("Cannot clip this layer")?;
                self.layer_action(action)?;
            }
            LayerAction::MoveLayer { id } => {
                let working = &self.engine.document().working;
                if working.occurrence != Some(occurrence_handle(id)?) || matches!(working.target, Some(SourceTarget::Coverage(_))) {
                    self.layer_action(LayerAction::Select { id, mask: false })?;
                }
                self.layer_action(LayerAction::Tool { tool: LayerCanvasTool::Move })?;
                self.objects.layer_move = true;
            }
            LayerAction::ToggleSelection { id } => {
                self.select_layer_row(id, false, true)?;
            }
            LayerAction::ReferenceSelection => {
                let targets = self.reference_selection();
                let mut references = self.engine.document().scene().references();
                if self.reference_action_removes() { references.retain(|id| !targets.contains(id)); }
                else { references.extend(targets); self.set_selected_layers(self.engine.document().working.occurrence.into_iter().collect())?; }
                self.set_references(references)?;
            }
            LayerAction::Tool { tool } => {
                if tool.returns_to_artwork() { self.return_to_artwork()?; }
                if matches!(tool, LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::PaintUnfilled {..})
                    && matches!(self.engine.document().working.target, Some(SourceTarget::Coverage(_))) {
                    return Err(self.localization().text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST).to_string());
                }
                if tool.picks_color() {
                    self.eyedropper.layer = tool == LayerCanvasTool::PickLayer;
                    if self.eyedropper.picking.previous.is_none() { self.start_picker()?; }
                    else { self.configure_picker(ColorPickerAction::Source { layer: self.eyedropper.layer })?; }
                    return Ok(());
                }
                if let LayerCanvasTool::Selection { kind } = tool
                    && !matches!(kind, SelectionTool::Rectangle | SelectionTool::Ellipse | SelectionTool::Polygon | SelectionTool::Brush | SelectionTool::Tonal) {
                    return Err("Invalid geometric selection tool".into());
                }
                if let LayerCanvasTool::Figure { shape: FigureShape::Line, paint } = tool && paint != FigurePaint::Outline {
                    return Err("Lines only support an outline".into());
                }
                self.objects.layer_move = false;
                self.layer_interaction.vector_transform_return = None;
                if matches!(tool, LayerCanvasTool::Transform | LayerCanvasTool::Move) && self.object_target_for(tool).is_some() {
                    self.retire_for_choice_str()?;
                    self.cancel_layer_gesture()?;
                    return self.object_tool(tool);
                }
                if tool == LayerCanvasTool::Transform {
                    return self.begin_transform();
                }
                if tool == LayerCanvasTool::Crop {
                    return self.begin_crop(None);
                }
                if tool == LayerCanvasTool::RefineEdge {
                    return self.begin_refine_edge();
                }
                self.retire_for_choice_str()?;
                if let LayerCanvasTool::Ruler { kind } = tool {
                    self.choose_ruler_kind(kind);
                }
                if let LayerCanvasTool::Figure { shape, paint } = tool {
                    self.layer_interaction.figure = (shape, paint);
                }
                self.cancel_layer_gesture()?;
                if let Some(kind) = tool.selection_tool() {
                    self.selection_tools.options.tool = kind;
                }
                if let LayerCanvasTool::EncloseFill { source } | LayerCanvasTool::PaintUnfilled {source} = tool {
                    self.region_tools.source[2] = source;
                } else if let Some((fill, source, _)) = tool.region() {
                    self.region_tools.source[usize::from(fill)] = source;
                }
                if let LayerCanvasTool::Gradient {shape}=tool {
                    self.layer_interaction.gradient.shape=shape;
                }
                if !self.color_history.has_contact() { self.cancel_vector_color_scrub(); }
                self.set_canvas_tool(tool);
                self.refresh_tools();
            }
            LayerAction::Deselect => {
                self.return_to_artwork()?;
                let mut working = self.engine.document().working.clone(); working.selection = None;
                self.layer_edit(Edit::Working(working))?;
            }
            LayerAction::InvertSelection => {
                if !self.selection_masks.quick() { self.return_to_artwork()?; }
                let mut selection = self.current_selection().ok_or("Make a selection first")?;
                selection.inverted = !selection.inverted;
                let mut working = self.engine.document().working.clone(); working.selection = Some(selection);
                self.layer_edit(Edit::Working(working))?;
            }
            LayerAction::Collapse { id } => {
                let id = occurrence_handle(id)?;
                if !self.engine.document().scene().occurrence(id).is_some_and(|o| o.kind() == LayerKind::Group) { return Err("Choose a group".into()); }
                if !self.layer_interaction.collapsed.remove(&id) {
                    self.layer_interaction.collapsed.insert(id);
                    let doc = self.engine.document();
                    let mut working = doc.working.clone();
                    let concealed = working.layer_selection.iter().any(|h| self.layer_interaction.hidden_by_group(doc, *h));
                    working.layer_selection.retain(|h| !self.layer_interaction.hidden_by_group(doc, *h));
                    if working.occurrence.is_some_and(|h| self.layer_interaction.hidden_by_group(doc, h)) {
                        working.occurrence = Some(id); working.target = None; working.inspect_mask = None;
                    }
                    if concealed || working.occurrence == Some(id) { working.layer_selection.insert(id); working.layer_anchor = Some(id); }
                    self.layer_edit(Edit::Working(working))?;
                }
            }
            LayerAction::Lock { id, value } => self.set_layer_lock(id, layer_core::LayerLock::Editing, value)?,
            LayerAction::PositionLock { id, value } => self.set_layer_lock(id, layer_core::LayerLock::Position, value)?,
            LayerAction::PixelsLock { id, value } => self.set_layer_lock(id, layer_core::LayerLock::Pixels, value)?,
            LayerAction::Reference { id } => {
                let mut references = self.engine.document().scene().references();
                let handle = occurrence_handle(id)?;
                if !references.remove(&handle) { references.insert(handle); }
                self.set_references(references)?;
            }
            a @ (LayerAction::SoloSelected | LayerAction::Solo { .. }) => {
                let doc = self.engine.document();
                let scene = doc.scene();
                let target = match a {
                    LayerAction::Solo { id: 0 } => return Ok(()),
                    LayerAction::Solo { id } => Some(vec![occurrence_handle(id)?]),
                    _ => None,
                };
                if target.as_ref().is_some_and(|r| scene.occurrence(r[0]).is_none()) { return Err("Unknown layer".into()); }
                let solo_for = |roots: Vec<OccurrenceHandle>, previous: Option<&std::collections::BTreeMap<OccurrenceHandle, bool>>| {
                    let mut keep = doc.composition_members(&roots);
                    let mut reveal: BTreeSet<_> = roots.iter().copied().collect();
                    for id in roots {
                        let mut parent = scene.parent(id);
                        while let Some(p) = parent { keep.insert(p); reveal.insert(p); parent = scene.parent(p); }
                    }
                    scene.order().iter().map(|id| (*id, keep.contains(id) && (reveal.contains(id)
                        || previous.and_then(|p| p.get(id).copied()).unwrap_or_else(|| doc.effective_visibility(*id))))).collect::<Vec<_>>()
                };
                let mut snapshot = None;
                let next = if let Some(previous) = &doc.working.solo_visibility {
                    if let Some(desired) = target.map(|r| solo_for(r, Some(previous)))
                        .filter(|d| d.iter().any(|(id, v)| doc.effective_visibility(*id) != *v))
                    {
                        snapshot = Some(previous.clone());
                        desired
                    } else {
                        previous.iter().filter(|(id, _)| scene.occurrence(**id).is_some()).map(|(id, v)| (*id, *v)).collect()
                    }
                } else {
                    let roots = match target {
                        Some(r) => r,
                        None => { let r = doc.layer_roots(self.selected_layers()); if r.is_empty() { return Err("Select layers first".into()); } r }
                    };
                    snapshot = Some(scene.order().iter().map(|id| (*id, doc.effective_visibility(*id))).collect());
                    solo_for(roots, None)
                };
                let Edit::Batch(mut edits) = self.visibility_edit(next)? else { unreachable!() };
                let Some(Edit::Working(working)) = edits.last_mut() else { unreachable!() };
                working.solo_visibility = snapshot;
                self.layer_edit(Edit::Batch(edits))?;
            }
            a @ (LayerAction::Duplicate { .. } | LayerAction::DuplicateSelected) => {
                let doc = self.engine.document();
                let roots = if let LayerAction::Duplicate { id } = a { vec![occurrence_handle(id)?] } else { doc.layer_roots(self.selected_layers()) };
                let context = self.engine.evaluation_context(&doc.artwork);
                let (edit, copies) = doc.duplicate_layers_edit(&roots, &context).map_err(error)?;
                let mut candidate = doc.clone(); candidate.apply(edit.clone()).map_err(error)?;
                let mut edits = vec![edit];
                for id in &copies {
                    let mut copy = candidate.scene().occurrence(*id).ok_or("Unknown copied layer")?.clone();
                    let mut args = FluentArgs::new(); args.set("name", copy.name.as_ref());
                    copy.name = self.localization().format(MessageId::DOCUMENTS_COPY_NAME, &args).into();
                    edits.push(Edit::Occurrence(RecordChange::replace(&candidate.artwork.occurrences, *id, Some(copy))?));
                }
                let root = *copies.first().ok_or("Select layers first")?;
                let mut working = candidate.working.clone();
                working.occurrence = Some(root); working.target = candidate.scene().source_target(root); working.inspect_mask = None;
                working.layer_selection = copies.into_iter().collect(); working.layer_anchor = Some(root);
                edits.push(Edit::Working(working));
                self.layer_edit(Edit::Batch(edits))?;
            }
            LayerAction::Delete { id } => {
                let edit = self.layer_deletion_edit(&BTreeSet::from([occurrence_handle(id)?])).map_err(error)?;
                self.layer_edit(edit)?;
            }
            LayerAction::Reparent { id, parent, index } => {
                if let Some(edit) = self.layer_reparent_edit(id, parent, index)? { self.layer_edit(edit)?; }
            }
            LayerAction::Clip { id, value } => {
                let edit = self.engine.document().attachment_edit(occurrence_handle(id)?, value, false).map_err(error)?;
                self.layer_edit(edit)?;
            }
            LayerAction::AttachEffect { id, owner } => {
                let doc = self.engine.document();
                let id = occurrence_handle(id)?;
                let owner = occurrence_handle(owner)?;
                let index = doc.scene().attached_effects(owner).iter().filter(|h| **h != id).count();
                let edit = doc.attach_effect_edit(id, owner, index, false).map_err(error)?;
                self.layer_edit(edit)?;
            }
            LayerAction::TogglePassThrough { id } => {
                let id = occurrence_handle(id)?;
                let doc = self.engine.document();
                let group = doc.scene().occurrence(id).ok_or("Unknown group")?;
                let blend = if group.passes_through() { LayerBlend::Normal } else { LayerBlend::PassThrough };
                self.layer_edit(doc.group_blend_edit(id, blend).map_err(error)?)?;
            }
            LayerAction::Blend { id, value } => {
                let blend = LayerBlend::from_code(value).ok_or("Unknown blend mode")?;
                let handle = occurrence_handle(id)?;
                let targets = self.bulk_row_targets(handle);
                if targets.len() == 1 {
                    let doc = self.engine.document();
                    if doc.scene().occurrence(handle).is_some_and(|o| o.kind() == LayerKind::Group) {
                        self.layer_edit(doc.group_blend_edit(handle, blend).map_err(error)?)?;
                    } else {
                        let mut layer = self.editable_layer(id)?;
                        if blend == layer.blend { return Ok(()); }
                        layer.blend = blend;
                        self.layer_edit(self.occurrence_change(handle, layer)?)?;
                    }
                    return Ok(());
                }
                let mut candidate = self.engine.document().clone();
                let mut edits = Vec::new();
                for target in targets {
                    let Some(mut occurrence) = candidate.scene().occurrence(target).cloned() else { continue };
                    if occurrence.kind() == LayerKind::Selection || (blend == LayerBlend::PassThrough && occurrence.kind() != LayerKind::Group) { continue; }
                    if candidate.is_locked(target) { return Err("This layer is locked".into()); }
                    let edit = if occurrence.kind() == LayerKind::Group {
                        candidate.group_blend_edit(target, blend).map_err(error)?
                    } else if occurrence.blend != blend {
                        occurrence.blend = blend;
                        Edit::Occurrence(RecordChange::replace(&candidate.artwork.occurrences, target, Some(occurrence))?)
                    } else { continue };
                    if edit != Edit::Batch(Vec::new()) {
                        candidate.apply(edit.clone()).map_err(error)?;
                        edits.push(edit);
                    }
                }
                if !edits.is_empty() { self.layer_edit(Edit::Batch(edits))?; }
            }
            LayerAction::Clear { id } => {
                let handle = occurrence_handle(id)?;
                let doc = self.engine.document();
                if self.selected_layers().len() > 1 && self.selected_layers().contains(&handle) {
                    self.clear_selected_layers()?;
                } else if doc.scene().occurrence(handle).is_some_and(|o| o.kind() == LayerKind::Group) {
                    let leaves = doc.paint_leaves(&[handle]).map_err(|r| notices::drawing_refusal_for(doc, Some(&[handle]), r, self.localization()).to_string())?;
                    if leaves.iter().any(|h| doc.scene().occurrence(*h).is_some_and(|o| o.alpha_locked)) {
                        return Err(self.localization().text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST).to_string());
                    }
                    self.clear_paint_layers(&leaves)?;
                } else {
                    let layer = self.editable_layer(id)?;
                    match layer.content {
                        OccurrenceContent::Vector(vector) => {
                            let cleared = self.engine.document().artwork.vectors.get(vector).ok_or("Unknown vector layer")?.cleared();
                            self.layer_edit(Edit::Vector(RecordChange::replace(&self.engine.document().artwork.vectors, vector, Some(cleared))?))?
                        }
                        OccurrenceContent::Paint(_) => {
                            if let Some((lock, holder)) = doc.pixels_lock_holder(handle) {
                                return Err(notices::lock_holder_text(doc, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, self.localization()).to_string());
                            }
                            if layer.alpha_locked { return Err(self.localization().text(MessageId::COMMANDS_REFUSAL_SELECTION_PIXELS_ALPHA_LOCK_KEEPS_TRANSPARENCY_UNLOCK_THE_LAYER_FIRST).to_string()); }
                            self.clear_paint_layers(&[handle])?;
                        }
                        _ => {
                            if self.engine.document().working.occurrence == Some(handle) && self.refuse_object_content() { return Ok(()); }
                            return Err("Choose a paint layer".into());
                        }
                    }
                }
            }
            other => {
                let token = match &other {
                    LayerAction::Rename { id, .. } | LayerAction::AlphaLock { id, .. }
                    | LayerAction::ToggleAlphaLock { id }
                    | LayerAction::AddMask { id, .. } | LayerAction::DeleteMask { id } | LayerAction::ApplyMask { id }
                    | LayerAction::EnableMask { id, .. } | LayerAction::LinkMask { id, .. } | LayerAction::ShowMask { id, .. }
                    | LayerAction::InvertMask { id } | LayerAction::ClearMask { id, .. } => *id,
                    _ => unreachable!(),
                };
                let id = occurrence_handle(token)?;
                let mut layer = if matches!(other, LayerAction::ShowMask { .. }) { self.engine.document().scene().occurrence(id).ok_or("Unknown layer")?.clone() } else { self.editable_layer(token)? };
                let original_mask = layer.mask.as_ref().map(|mask| mask.source);
                let mut edits = Vec::new();
                let mut operations = Vec::new();
                match other {
                    LayerAction::Rename { name, .. } => {
                        if name.trim().is_empty() || name.chars().count() > 128 { return Err("Use a name of 1–128 characters".into()); }
                        layer.name = name.into(); self.state.layer_tools.rename_layer = None;
                    }
                    lock @ (LayerAction::AlphaLock { .. } | LayerAction::ToggleAlphaLock { .. }) => {
                        if layer.kind() != LayerKind::Paint { return Err("Alpha lock needs a paint layer".into()); }
                        layer.alpha_locked = if let LayerAction::AlphaLock { value, .. } = lock { value } else { !layer.alpha_locked };
                    }
                    LayerAction::AddMask { replace, .. } => {
                        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_tool)?;
                        self.set_canvas_tool(LayerCanvasTool::Paint); self.refresh_tools();
                        if let Some(mask) = &layer.mask && !replace {
                            let mut working = self.engine.document().working.clone();
                            working.occurrence = Some(id); working.target = Some(SourceTarget::Coverage(mask.source)); working.inspect_mask = None;
                            self.layer_edit(Edit::Working(working))?;
                            return Ok(());
                        }
                        if layer.mask.is_none() || replace {
                            let doc = self.engine.document();
                            let (source, mask, operation) = self.selection_mask(&layer, hide_selection, doc.scene().parent(id), doc.scene().local_extent(id))?;
                            operations.extend(operation.map(|operation| (SourceTarget::Coverage(mask.source), operation)));
                            layer.mask = Some(mask); edits.push(Edit::Coverage(source));
                        }
                        let mut working = self.engine.document().working.clone(); working.selection = None; working.occurrence = Some(id);
                        working.target = Some(SourceTarget::Coverage(layer.mask.as_ref().unwrap().source)); working.inspect_mask = None;
                        edits.push(Edit::Working(working));
                    }
                    LayerAction::DeleteMask { .. } => { layer.mask = None; }
                    LayerAction::ApplyMask { .. } if layer.kind() == LayerKind::Object => return self.rasterize_layer(id, true),
                    LayerAction::ApplyMask { .. } => {
                        if let Some(reason) = apply_mask_refusal(layer.kind(), self.localization()) { return Err(reason.to_string()); }
                        let mut mask = layer.mask.take().ok_or("No mask")?;
                        if !mask.enabled { return Err("Enable the mask before applying it".into()); }
                        let doc = self.engine.document();
                        let target = doc.scene().source_target(id).ok_or("Choose a paint layer")?;
                        let mask_target = SourceTarget::Coverage(mask.source);
                        for target in [target, mask_target] { doc.validate_content_write(target).map_err(|reason| notices::drawing_refusal_for(doc, Some(&[id]), reason, self.localization()).to_string())?; }
                        mask.offset = layer_core::offsets::checked_sub(doc.scene().target_origin(mask_target), doc.scene().target_origin(target)).ok_or("A layer offset exceeds the editor's range")?; mask.linked = false;
                        let coverage = CoverageSnapshot { target: mask.source, source: doc.artwork.coverage.get(mask.source).ok_or("Unknown mask")?.clone(), selection: None, use_: mask };
                        let OccurrenceContent::Paint(handle) = layer.content else { unreachable!() };
                        let mut source = doc.artwork.paint.get(handle).ok_or("Unknown source")?.clone();
                        Arc::make_mut(&mut source.operations).push(layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage, kind: layer_core::RasterOperationKind::ApplyMask });
                        edits.push(Edit::Paint(RecordChange::replace(&doc.artwork.paint, handle, Some(source))?));
                    }
                    LayerAction::EnableMask { value, .. } => { layer.mask.as_mut().ok_or("No mask")?.enabled = value; }
                    LayerAction::LinkMask { value, .. } => {
                        let owner = layer.clone(); layer.mask.as_mut().ok_or("No mask")?.set_linked(value, &owner).map_err(error)?;
                    }
                    LayerAction::ShowMask { value, .. } => {
                        let mask = layer.mask.as_ref().ok_or("No mask")?;
                        let mut working = self.engine.document().working.clone();
                        working.inspect_mask = value.then_some(id);
                        if value { working.occurrence = Some(id); working.target = Some(SourceTarget::Coverage(mask.source)); }
                        self.layer_edit(Edit::Working(working))?; return Ok(());
                    }
                    LayerAction::InvertMask { .. } => { let mask = layer.mask.as_mut().ok_or("No mask")?; mask.inverted = !mask.inverted; }
                    LayerAction::ClearMask { reveal, .. } => {
                        let mask = layer.mask.as_mut().ok_or("No mask")?;
                        let mut source = self.engine.document().artwork.coverage.get(mask.source).ok_or("Unknown mask")?.clone();
                        source.raster = Default::default(); source.operations = Arc::default(); source.default_coverage = f32::from(reveal); mask.inverted = false;
                        edits.push(Edit::Coverage(RecordChange::replace(&self.engine.document().artwork.coverage, mask.source, Some(source))?));
                    }
                    _ => unreachable!(),
                }
                if let Some(source) = original_mask && layer.mask.as_ref().map(|mask| mask.source) != Some(source)
                    && !self.engine.document().artwork.occurrences.iter().any(|(h, _, o)| h != id && o.mask.as_ref().is_some_and(|mask| mask.source == source)) {
                    edits.push(Edit::Coverage(RecordChange::remove(&self.engine.document().artwork.coverage, source)?));
                }
                if self.engine.document().scene().occurrence(id) != Some(&layer) { edits.push(self.occurrence_change(id, layer)?); }
                self.layer_edit_with(Edit::Batch(edits), operations)?;
            }
        }
        Ok(())
    }
    /// How a new group blends: Pass Through when the setting asks for it.
    pub(super) fn new_group_blend(&self) -> LayerBlend {
        if self.state.settings.pass_through_groups { LayerBlend::PassThrough } else { LayerBlend::Normal }
    }
    /// The layer's blend modes in `LayerBlend::MENU` groups, as radio items.
    /// Float documents offer only modes defined above 1, and only groups offer
    /// Pass Through, plus the current one.
    fn blend_sections(&self, handle: OccurrenceHandle, layer: &Occurrence) -> Vec<Vec<ContextMenuItem>> {
        let doc = self.engine.document();
        let enabled = LayerControls::for_layer(doc, handle, layer).blend;
        let current = layer.blend;
        let float = doc.composition().color.depth.is_float();
        LayerBlend::MENU
            .iter()
            .map(|group| {
                group
                    .iter()
                    .filter(|b| b.offered(layer.kind(), float) || **b == current)
                    .map(|b| ContextMenuItem {
                        enabled,
                        ..ContextMenuItem::command(
                            super::effects::blend_label(*b, self.localization()).as_ref(),
                            self.wrap_layer_action(LayerAction::Blend { id: occurrence_token(handle), value: b.code() }),
                        ).radio(*b == current)
                    })
                    .collect()
            })
            .filter(|items: &Vec<_>| !items.is_empty())
            .collect()
    }
    /// The grouped menu that the layer header's blend control opens.
    pub fn layer_blend_menu(&self, id: u64) -> Result<ContextMenu, String> {
        let handle = occurrence_handle(id)?;
        let layer = self.engine.document().scene().occurrence(handle).ok_or("Unknown layer")?;
        Ok(ContextMenu { title: self.localization().text(MessageId::RESOURCES_LAYER_MENU_BLEND_MODE).to_string(), sections: self.blend_sections(handle, layer) })
    }
    pub(super) fn layer_footer(&self) -> Vec<LayerFooterSlot> {
        use LayerAction as A;
        let l = self.localization();
        let tools = &self.state.layer_tools;
        let enabled = |id| self.published_command(id).enabled;
        let invoke = |command: CommandId| (UiAction::Invoke { command }, enabled(command));
        let invoke_doc = |command: CommandId| (UiAction::layer_edit(self.layer_document_target(), UiAction::Invoke { command }), enabled(command));
        let add = enabled(CommandId::AddLayer);
        LayerFooterButton::ORDER.into_iter().map(|button| {
            let item = |label: Arc<str>, icon: &str, (action, enabled): (UiAction, bool)| ContextMenuItem { icon: Some(format!("layer-{icon}-symbolic").into()), enabled, ..ContextMenuItem::command(label.as_ref(), action) };
            let item = match button {
                LayerFooterButton::NewLayer => item(l.text(MessageId::COMMAND_ADD_LAYER), "add-layer", (self.wrap_layer_action(A::New { group: false, clipped: false }), add)),
                LayerFooterButton::NewVectorLayer => item(l.text(MessageId::COMMAND_NEW_VECTOR_LAYER), "add-vector-layer", invoke_doc(CommandId::NewVectorLayer)),
                LayerFooterButton::NewText => item(l.text(MessageId::COMMAND_NEW_TEXT), "text", invoke_doc(CommandId::NewText)),
                LayerFooterButton::NewGroup => item(l.text(MessageId::RESOURCES_LAYER_MENU_NEW_GROUP), "folder", (self.wrap_layer_action(A::New { group: true, clipped: false }), add)),
                LayerFooterButton::NewSelectionLayer => item(l.text(MessageId::COMMAND_NEW_SELECTION_LAYER), "selection-brush", invoke_doc(CommandId::NewSelectionLayer)),
                LayerFooterButton::AddMask => {
                    let id = tools.editing_layer.as_ref().map_or(0, |layer| layer.id);
                    item(l.text(MessageId::RESOURCES_LAYER_MENU_ADD_MASK), "mask", (self.wrap_layer_action(A::AddMask { id, replace: false }), tools.controls.mask && tools.editing_layer.is_some()))
                }
                LayerFooterButton::AddFilter => ContextMenuItem {
                    icon: Some("layer-add-filter-symbolic".into()),
                    ..ContextMenuItem::submenu(l.text(MessageId::RESOURCES_LAYER_ADD_FILTER).as_ref(), tools.add_filter.clone().map(|menu| menu.sections).unwrap_or_default())
                },
                LayerFooterButton::ImportImage => item(l.text(MessageId::COMMAND_IMPORT_IMAGE), "image", invoke(CommandId::ImportImage)),
                LayerFooterButton::Delete => item(l.text(MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS), "delete", (self.wrap_layer_action(A::DeleteSelected), tools.can_delete)),
            };
            LayerFooterSlot { button, min_width: button.min_width(), item }
        }).collect()
    }
    pub fn layer_menu(&self, id: u64, mask: bool) -> Result<ContextMenu, String> {
        self.layer_menu_with(id, mask, true)
    }
    pub(crate) fn layer_menu_with(&self, id: u64, mask: bool, filters: bool) -> Result<ContextMenu, String> {
        if id == 0 && self.selection_masks.quick() { return Ok(self.quick_mask_menu()); }
        let handle = occurrence_handle(id)?;
        let layer = self.engine.document().scene().occurrence(handle).ok_or("Unknown layer")?;
        if layer.kind() == LayerKind::Selection { return self.selection_layer_menu(handle); }
        let mut args = FluentArgs::new(); args.set("name", layer.name.as_ref());
        let title = self.localization().format(if mask { MessageId::RESOURCES_LAYER_MENU_MASK_TITLE } else if layer.kind() == LayerKind::Group { MessageId::RESOURCES_LAYER_MENU_GROUP_TITLE } else { MessageId::RESOURCES_LAYER_MENU_LAYER_TITLE }, &args);
        Ok(ContextMenu { title, sections: self.layer_menu_sections(id, mask, filters, false)? }
            .with_shortcuts_localized(&self.state.settings, self.state.platform, self.localization()))
    }
    pub(super) fn application_layer_sections(&self) -> Vec<Vec<ContextMenuItem>> {
        let doc = self.engine.document();
        let active = doc.working.occurrence;
        let mask = doc.working.target.is_some_and(SourceTarget::is_coverage);
        let mut sections = active.and_then(|h| self.layer_menu_sections(occurrence_token(h), mask, false, true).ok()).unwrap_or_default();
        if mask || active.and_then(|h| doc.scene().occurrence(h)).is_none_or(|l| l.kind() == LayerKind::Selection) {
            sections.insert(0, vec![self.new_layer_submenu(active)]);
        }
        sections
    }
    fn new_layer_submenu(&self, handle: Option<OccurrenceHandle>) -> ContextMenuItem {
        use LayerAction as A;
        let doc = self.engine.document();
        let scene = doc.scene();
        let l = self.localization();
        let parent = handle.and_then(|h| if scene.occurrence(h).is_some_and(|o| o.kind() == LayerKind::Group) { Some(h) } else { scene.parent(h) });
        let open = !parent.is_some_and(|p| doc.is_locked(p));
        let group = if self.selected_layers().len() > 1 { doc.group_layers_edit(&doc.layer_roots(self.selected_layers()), self.new_group_blend(), "").is_ok() } else { open };
        let item = |label: std::sync::Arc<str>, action: A, enabled: bool| ContextMenuItem { enabled, ..ContextMenuItem::command(label.as_ref(), self.wrap_layer_action(action)) };
        let mut sections = vec![vec![
            item(l.text(MessageId::COMMAND_ADD_LAYER), A::New { group: false, clipped: false }, open),
            item(l.text(MessageId::RESOURCES_LAYER_MENU_NEW_CLIPPING_LAYER), A::New { group: false, clipped: true }, open && handle.is_some_and(|h| scene.eligible_target(h))),
            item(l.text(MessageId::RESOURCES_LAYER_MENU_NEW_GROUP), A::New { group: true, clipped: false }, group),
            item(CommandId::NewVectorLayer.localized_label(l), A::NewVector, open),
            ContextMenuItem { enabled: open, ..ContextMenuItem::command(CommandId::NewText.localized_label(l).as_ref(), UiAction::layer_edit(self.layer_document_target(), UiAction::Invoke { command: CommandId::NewText })) },
        ]];
        if handle.is_some() && handle == doc.working.occurrence {
            sections.push(self.fill_layer_items());
            sections.push([CommandId::CopySelectionToLayer, CommandId::CutSelectionToLayer].map(|command| {
                let state = self.published_command(command);
                ContextMenuItem { enabled: state.enabled, ..ContextMenuItem::command(state.label.as_ref(), UiAction::layer_edit(self.layer_working_target(), UiAction::Invoke { command })) }
            }).into());
        }
        ContextMenuItem::submenu(l.text(MessageId::RESOURCES_LAYER_MENU_NEW).as_ref(), sections)
    }
    pub(super) fn layer_menu_sections(&self, id: u64, mask: bool, filters: bool, application: bool) -> Result<Vec<Vec<ContextMenuItem>>, String> {
        use LayerAction as A;
        if id == 0 && self.selection_masks.quick() { return Ok(self.quick_mask_menu().sections); }
        let doc = self.engine.document();
        let handle = occurrence_handle(id)?;
        let l = doc.scene().occurrence(handle).ok_or("Unknown layer")?;
        if l.kind() == LayerKind::Selection { return self.selection_layer_menu(handle).map(|menu| menu.sections); }
        let locked = doc.is_locked(handle);
        let paint = l.kind() == LayerKind::Paint;
        let controls = LayerControls::for_layer(doc, handle, l);
        let accepts_mask = !layer_core::paper::is_paper_layer(doc.scene(), handle);
        let roots = doc.layer_roots(self.selected_layers());
        let multiple = roots.len() > 1 && self.selected_layers().contains(&handle);
        let item = |label: &str, action: A| {
            let enabled = match &action {
                A::RepairSourceProfile { .. } | A::RasterizeSource { .. } => self.can_edit_original(handle) && !self.state.document_file.busy,
                A::GroupSelected => doc.group_layers_edit(&roots, LayerBlend::Normal, "").is_ok(),
                A::Ungroup { .. } => doc.ungroup_layer_edit(handle).is_ok(),
                A::DeleteSelected => self.can_delete_layer_rows(self.selected_layers()),
                A::Delete { .. } => self.can_delete_layer_rows(&BTreeSet::from([handle])),
                A::DuplicateSelected => doc.validate_duplicate_layers(&roots).is_ok(),
                A::Duplicate { .. } => doc.validate_duplicate_layers(&[handle]).is_ok(),
                A::Select { .. } | A::ShowMask { .. } => true,
                A::CopyMask { .. } => l.mask.is_some(),
                A::PasteMask { .. } => {
                    accepts_mask && !locked && self.copied_mask_use(handle).is_ok()
                }
                A::AddMask { .. } => accepts_mask && !locked,
                A::Reference { .. } => matches!(l.kind(), LayerKind::Paint | LayerKind::Object | LayerKind::Group),
                A::ReferenceSelection => !self.reference_selection().is_empty(),
                A::Lock { .. } | A::PositionLock { .. } | A::PixelsLock { .. } => controls.edit_lock,
                A::AlphaLock { .. } => controls.alpha_lock,
                A::Clear { .. } => paint && !doc.is_pixels_locked(handle),
                A::MaskSelection { .. } => accepts_mask && !locked && doc.working.selection.is_some(),
                A::ApplyMask { .. } => {
                    paint && !doc.is_pixels_locked(handle) && l.mask.as_ref().is_some_and(|m| m.enabled)
                }
                A::InvertSelection | A::Deselect => doc.working.selection.is_some(),
                A::FillSelection => controls.fill && doc.working.selection.is_some(),
                A::Tool {
                    tool: LayerCanvasTool::LassoFill,
                } => controls.fill,
                A::Tool {
                    tool: LayerCanvasTool::Select,
                } => true,
                A::Visibility { .. }
                | A::ShowParents { .. }
                | A::ShowAll
                | A::SelectAllLayers { .. } => true,
                A::SoloSelected => !roots.is_empty() || doc.working.solo_visibility.is_some(),
                _ => !locked,
            };
            let mut item = ContextMenuItem::command(label, self.wrap_layer_action(action));
            item.enabled = enabled;
            item
        };
        let check = |label: &str, action, checked| {
            let mut item = item(label, action);
            item.selected = Some(checked);
            item
        };
        let routed = |label: &str, command: CommandId, action: A| {
            if Some(handle) != doc.working.occurrence {
                return item(label, action);
            }
            let state = self.published_command(command);
            ContextMenuItem {
                enabled: state.enabled,
                selected: command.is_toggle().then_some(state.selected),
                ..ContextMenuItem::command(label, UiAction::layer_edit(self.layer_working_target(), UiAction::Invoke { command }))
            }
        };
        let mask_selection = || {
            vec![
                item(
                    self.localization().text(if l.mask.is_some() { MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_REVEAL_SELECTION } else { MessageId::RESOURCES_LAYER_MENU_MASK_REVEAL_SELECTION }).as_ref(),
                    A::MaskSelection { id, hide: false },
                ),
                item(
                    self.localization().text(if l.mask.is_some() { MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_HIDE_SELECTION } else { MessageId::RESOURCES_LAYER_MENU_MASK_HIDE_SELECTION }).as_ref(),
                    A::MaskSelection { id, hide: true },
                ),
            ]
        };
        let mut sections = if mask {
            let m = l.mask.as_ref().ok_or("No mask")?;
            vec![
                vec![
                    routed(self.localization().text(MessageId::RESOURCES_LAYER_MENU_EDIT_LAYER_CONTENT).as_ref(), CommandId::EditLayerContent, A::Select { id, mask: false }),
                    check(
                        self.localization().text(MessageId::RESOURCES_LAYER_MENU_SHOW_MASK_AREA).as_ref(),
                        A::ShowMask {
                            id,
                            value: !(doc.working.inspect_mask == Some(handle)),
                        },
                        doc.working.inspect_mask == Some(handle),
                    ),
                    ContextMenuItem {
                        selected: Some(m.enabled),
                        ..routed(
                            self.localization().text(MessageId::RESOURCES_LAYER_MENU_ENABLE_MASK).as_ref(),
                            CommandId::LayerMaskEnabled,
                            A::EnableMask {
                                id,
                                value: !m.enabled,
                            },
                        )
                    },
                    check(
                        self.localization().text(MessageId::RESOURCES_LAYER_MENU_LINK_MASK_TO_LAYER).as_ref(),
                        A::LinkMask {
                            id,
                            value: !m.linked,
                        },
                        m.linked,
                    ),
                ],
                mask_selection(),
                vec![
                    item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_COPY_MASK).as_ref(), A::CopyMask { id }),
                    item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_REPLACE_WITH_COPIED_MASK).as_ref(), A::PasteMask { id }),
                    routed(self.localization().text(MessageId::RESOURCES_LAYER_MENU_INVERT_MASK).as_ref(), CommandId::InvertLayerMask, A::InvertMask { id }),
                    item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_REVEAL_ALL).as_ref(), A::ClearMask { id, reveal: true }),
                    item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_HIDE_ALL).as_ref(), A::ClearMask { id, reveal: false }),
                ],
                vec![
                    routed(self.localization().text(if l.kind() == LayerKind::Object { MessageId::COMMAND_RASTERIZE_AND_APPLY_MASK } else { MessageId::RESOURCES_LAYER_MENU_APPLY_MASK_TO_LAYER }).as_ref(), CommandId::ApplyLayerMask, A::ApplyMask { id }),
                    item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_DELETE_MASK).as_ref(), A::DeleteMask { id }),
                ],
            ]
        } else {
            let mut organization = vec![
                item(
                    self.localization().text(if l.kind() == LayerKind::Group { MessageId::RESOURCES_LAYER_MENU_RENAME_GROUP } else { MessageId::RESOURCES_LAYER_MENU_RENAME_LAYER }).as_ref(),
                    A::BeginRename { id },
                ),
                item(
                    self.localization().text(if multiple { MessageId::RESOURCES_LAYER_MENU_DUPLICATE_SELECTED_LAYERS } else { MessageId::RESOURCES_LAYER_MENU_DUPLICATE }).as_ref(),
                    if multiple {
                        A::DuplicateSelected
                    } else {
                        A::Duplicate { id }
                    },
                ),
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_GROUP_SELECTED_LAYERS).as_ref(), A::GroupSelected),
            ];
            if l.kind() == LayerKind::Group {
                organization.push(item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_UNGROUP).as_ref(), A::Ungroup { id }));
            }
            let mask_menu = if l.mask.is_some() {
                let mut sections = self.layer_menu_sections(id, true, false, false)?;
                sections[0][0] = routed(self.localization().text(MessageId::RESOURCES_LAYER_MENU_EDIT_MASK).as_ref(), CommandId::EditLayerMask, A::Select { id, mask: true });
                sections
            } else {
                vec![
                    vec![item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_ADD_MASK).as_ref(), A::AddMask { id, replace: false })],
                    mask_selection(),
                    vec![item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_PASTE_MASK).as_ref(), A::PasteMask { id })],
                ]
            };
            let rows = vec![vec![
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_SELECT_ALL_LAYER_ROWS).as_ref(), A::SelectAllLayers { selected: true }),
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_CLEAR_LAYER_ROW_SELECTION).as_ref(), A::SelectAllLayers { selected: false }),
            ]];
            let mut selection = vec![vec![
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_FILL_SELECTION).as_ref(), A::FillSelection),
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_INVERT_SELECTION).as_ref(), A::InvertSelection), item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_DESELECT_PIXELS).as_ref(), A::Deselect),
            ]];
            if matches!(l.kind(), LayerKind::Paint | LayerKind::Object) {
                selection.insert(0,self.coverage_menu_items(id,false));
            }
            let visibility = vec![vec![
                check(
                    self.localization().text(MessageId::RESOURCES_LAYER_MENU_SHOW_LAYER).as_ref(),
                    A::Visibility {
                        id,
                        value: !doc.effective_visibility(handle),
                    },
                    doc.effective_visibility(handle),
                ),
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_SHOW_LAYER_AND_PARENT_GROUPS).as_ref(), A::ShowParents { id }),
                check(
                    self.localization().text(MessageId::RESOURCES_LAYER_MENU_ISOLATE_SELECTED_LAYERS).as_ref(),
                    A::SoloSelected,
                    doc.working.solo_visibility.is_some(),
                ),
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_SHOW_ALL_LAYERS).as_ref(), A::ShowAll),
            ]];
            let mut protection = Vec::new();
            if paint {
                protection.push(check(
                    self.localization().text(MessageId::RESOURCES_LAYER_MENU_ALPHA_LOCK).as_ref(),
                    A::AlphaLock {
                        id,
                        value: !l.alpha_locked,
                    },
                    l.alpha_locked,
                ));
            }
            if l.positioned() {
                protection.push(check(
                    self.localization().text(MessageId::RESOURCES_LAYER_MENU_LOCK_POSITION).as_ref(),
                    A::PositionLock { id, value: !l.position_locked },
                    l.position_locked,
                ));
            }
            if paint {
                protection.push(check(
                    self.localization().text(MessageId::RESOURCES_LAYER_MENU_LOCK_PIXELS).as_ref(),
                    A::PixelsLock { id, value: !l.pixels_locked },
                    l.pixels_locked,
                ));
            }
            protection.push(check(
                self.localization().text(MessageId::RESOURCES_LAYER_MENU_LOCK_EDITING).as_ref(),
                A::Lock { id, value: !l.locked },
                l.locked,
            ));
            if let Some(mut mode) = crate::layer_relationships::group_mode_menu(doc, handle, self.localization()) {
                mode.action = mode.action.map(|action| UiAction::layer_edit(self.layer_document_target(), action));
                protection.push(mode);
            }
            let mut attachment = crate::layer_relationships::attachment_control(doc, Some(handle), self.localization()).menu_item();
            attachment.action = attachment.action.map(|action| UiAction::layer_edit(self.layer_document_target(), action));
            protection.push(attachment);
            protection.push(if multiple {
                item(self.localization().text(MessageId::RESOURCES_LAYER_MENU_USE_SELECTED_LAYERS_AS_REFERENCES).as_ref(), A::ReferenceSelection)
            } else {
                check(self.localization().text(MessageId::RESOURCES_LAYER_MENU_USE_AS_REFERENCE).as_ref(), A::Reference { id }, l.reference)
            });
            if Some(handle) == doc.working.occurrence {
                let state = self.published_command(CommandId::UseReferenceBelow);
                let mut below = ContextMenuItem::command(state.label.as_ref(), UiAction::layer_edit(self.layer_working_target(), UiAction::Invoke { command: state.id }));
                below.enabled = state.enabled;
                protection.push(below);
            }
            if doc.scene().paint_source(handle).and_then(|s| s.base.as_ref()).is_some_and(|s| s.is_original()) {
                protection.push(item(self.localization().text(MessageId::COMMAND_REPAIR_SOURCE_PROFILE).as_ref(), A::RepairSourceProfile { id }));
                protection.push(item(self.localization().text(MessageId::COMMAND_RASTERIZE_SOURCE).as_ref(), A::RasterizeSource { id }));
                if Some(handle) == doc.working.occurrence {
                    let state = self.published_command(CommandId::DiscardPaintEdits);
                    let mut revert = ContextMenuItem::command(state.label.as_ref(), UiAction::layer_edit(self.layer_working_target(), UiAction::Invoke { command: state.id }));
                    revert.enabled = state.enabled;
                    protection.push(revert);
                }
            }
            let mut destructive = Vec::new();
            if application {
                let clear = self.published_command(CommandId::ClearLayer);
                if paint || clear.enabled {
                    destructive.push(ContextMenuItem {
                        enabled: clear.enabled,
                        ..ContextMenuItem::command(clear.label.as_ref(), UiAction::layer_edit(self.layer_working_target(), UiAction::Invoke { command: CommandId::ClearLayer }))
                    });
                }
            } else if paint {
                destructive.push(item(CommandId::ClearLayer.localized_label(self.localization()).as_ref(), A::Clear { id }));
            }
            destructive.push(item(
                self.localization().text(if multiple { MessageId::RESOURCES_LAYER_MENU_DELETE_SELECTED_LAYERS } else if l.kind() == LayerKind::Group && self.layer_interaction.collapsed.contains(&handle) { MessageId::RESOURCES_LAYER_MENU_DELETE_GROUP_AND_CONTENTS } else { MessageId::COMMAND_DELETE_LAYER }).as_ref(),
                if multiple {
                    A::DeleteSelected
                } else {
                    A::Delete { id }
                },
            ));
            vec![
                [
                    Some(self.new_layer_submenu(Some(handle))),
                    (filters && !mask).then(|| self.layer_filter_menu(handle)).flatten()
                        .map(|menu| ContextMenuItem { icon: Some("layer-add-filter-symbolic".into()), ..ContextMenuItem::submenu(&menu.title, menu.sections) }),
                ]
                .into_iter()
                .flatten()
                .collect(),
                vec![
                    ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_ORGANIZE).as_ref(), vec![organization]),
                    ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_BLEND_MODE).as_ref(), self.blend_sections(handle, l)),
                    ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_LAYER_SETTINGS).as_ref(), vec![protection]),
                ],
                [
                    Some(ContextMenuItem::submenu(self.localization().text(MessageId::TOOLBAR_MASK).as_ref(), mask_menu)),
                    Some(ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_PIXEL_SELECTION).as_ref(), selection)),
                    Some(ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_LAYER_ROW_SELECTION).as_ref(), rows)),
                    Some(ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_VISIBILITY).as_ref(), visibility)),
                    Some(item(
                        self.localization().text(MessageId::RESOURCES_LAYER_MENU_MOVE_LAYER_MASK).as_ref(),
                        A::MoveLayer { id },
                    )),
                    (!application && (multiple || l.positioned())).then(|| self.align_submenu(true)),
                ]
                .into_iter()
                .flatten()
                .collect(),
                self.merge_menu_items(handle).into_iter().chain(self.conversion_menu_items(handle)).collect(),
                destructive,
            ]
        };
        if mask { sections.push(vec![ContextMenuItem::submenu(self.localization().text(MessageId::RESOURCES_LAYER_MENU_PIXEL_SELECTION).as_ref(),vec![self.coverage_menu_items(id,true)])]); }
        if l.kind() == LayerKind::Group {
            sections.insert(0, vec![
                ContextMenuItem { enabled: !locked, ..ContextMenuItem::command(self.localization().text(MessageId::RESOURCES_LAYER_MENU_NEW_SELECTION_LAYER_IN_GROUP).as_ref(), UiAction::layer_edit(self.layer_document_target(), UiAction::Selection { action: SelectionAction::NewLayer { parent: Some(id), save_current: false } })) },
                ContextMenuItem { enabled: !locked && self.current_selection().is_some(), ..ContextMenuItem::command(self.localization().text(MessageId::RESOURCES_LAYER_MENU_SAVE_CURRENT_SELECTION_IN_GROUP).as_ref(), UiAction::layer_edit(self.layer_working_target(), UiAction::Selection { action: SelectionAction::NewLayer { parent: Some(id), save_current: true } })) },
            ]);
        }
        Ok(sections)
    }
    pub(super) fn object_move_picks_on_down(&self, tool: layer_engine::ToolKind) -> bool {
        let doc = self.engine.document();
        if self.finger_object_tool() != LayerCanvasTool::Move || self.operation.active()
            || self.objects.placing() || self.objects.layer_move || self.selection_masks.target().is_some()
            || (doc.working.selection.is_some() && self.finger.object.is_none())
            || matches!(doc.working.target, Some(SourceTarget::Coverage(_)))
            || self.choosing_text_path() || self.choosing_balloon_target()
        { return false; }
        if tool == layer_engine::ToolKind::Finger && !self.finger_drawing() { return true; }
        let scene = doc.scene();
        doc.working.occurrence.is_none_or(|layer| {
            if scene.vector_layer(layer).is_some() { doc.layer_roots(self.selected_layers()).len() <= 1 }
            else { scene.object_layer(layer).is_some() && doc.working.layer_selection.iter().all(|h| scene.object_layer(*h).is_some()) }
        })
    }

    pub(super) fn object_selected_wins(&self, point: [f64; 2], tool: layer_engine::ToolKind) -> bool {
        if self.object_picking_enabled()
            && self.object_hit(point, tool).is_some_and(|h| h != super::transform_frame::FrameHandle::Move || !self.interaction.modifiers.shift)
        { return true; }
        let Some(layer) = self.vector_move_layer() else { return false; };
        let reach = self.handle_reach(tool);
        if self.text_bracket_at(point, tool).is_some()
            || self.hit_balloon_handle(point, reach).is_some()
        { return true; }
        if self.selected_single_balloon().is_none()
            && self.vector_frame().and_then(|f| f.hit(point, f64::from(self.ruler_unit()), reach))
                .is_some_and(|h| matches!(h, super::transform_frame::FrameHandle::Scale(_) | super::transform_frame::FrameHandle::Rotate))
        { return true; }
        self.engine.document().is_locked(layer) && self.selected_vector_items().is_some()
            && self.vector_frame().and_then(|f| f.unit.inverse())
                .is_some_and(|inv| { let q = inv.map(point); (0.0..=1.0).contains(&q[0]) && (0.0..=1.0).contains(&q[1]) })
    }

    fn object_move_down(&mut self, event: PenEvent, p: Point) -> Result<Option<bool>, String> {
        let point = self.pointer64([event.surface_position.x, event.surface_position.y]);
        if !point.iter().all(|v| v.is_finite()) { return Err("Invalid canvas point".into()); }
        if self.vector_move_layer().is_some() && (self.drain_vector_tap(&event)? || (!self.choosing_balloon_target() && self.balloon_handle_pen(event, p)?)) {
            return Ok(Some(true));
        }
        if self.object_selected_wins(point, event.tool) || (self.interaction.modifiers.shift && (self.vector_move_layer().is_some() || self.object_picking_enabled())) {
            return Ok(None);
        }
        match self.pick_canvas_object(point, self.vector_pick_reach(event.tool), self.object_picks_all_layers()) {
            Some(super::vector_moves::CanvasObjectPick::Vector { layer, .. }) if self.vector_move_layer() != Some(layer) => {
                Ok(Some(self.begin_picked_vector_drag(event, p, layer)?))
            }
            Some(super::vector_moves::CanvasObjectPick::Image { layer, object }) => {
                self.begin_object_gesture(point, event.tool, Some((layer, object)))?;
                Ok(Some(true))
            }
            _ => Ok(None),
        }
    }

    pub(super) fn object_tool_pen(&mut self, event: PenEvent, p: Point, existing_only: bool) -> Result<bool, String> {
        if self.object_tap_or_double_click(event, p)? { return Ok(true); }
        if event.tool == layer_engine::ToolKind::Finger && self.finger.object.is_some() && !self.typing.open() {
            if !self.object_pen(event)? && !self.vector_move_pen(event, p)? { let _ = self.operation_ruler_pen(event, p)?; }
            return Ok(true);
        }
        if self.content_bounds.moving.is_some() || self.tonal_active() || self.refining_edge()
            || matches!(self.layer_interaction.tool, LayerCanvasTool::Selection { .. })
        {
            return Ok(false);
        }
        if matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. }) {
            if !existing_only { self.ruler_pen(event, p)?; return Ok(true); }
            if self.rulers.prompt.is_some() || self.rulers.matching.is_some() { return Ok(false); }
            let had = self.rulers.selected.is_some();
            return Ok(self.operation_ruler_pen(event, p)? || (had && self.rulers.selected.is_none()));
        }
        if event.phase == PenPhase::Down && self.object_move_picks_on_down(event.tool)
            && let Some(handled) = self.object_move_down(event, p)?
        {
            return Ok(handled);
        }
        if self.object_pen(event)? || self.vector_move_pen(event, p)? || (!existing_only && self.vector_path_pen(event, p)?)
            || self.vector_points_pen(event, p)? || (!existing_only && (self.vector_correct_pen(event, p)? || self.balloon_pen(event, p)?))
            || self.text_pen(event, p)?
        {
            return Ok(true);
        }
        if self.layer_interaction.tool == LayerCanvasTool::Move && !self.operation.active() {
            let had = self.rulers.selected.is_some();
            if self.operation_ruler_pen(event, p)? || (existing_only && had && self.rulers.selected.is_none()) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn layer_pen(&mut self, event: PenEvent) -> Result<(), String> {
        let p = self
            .state
            .camera
            .input_transform()
            .map(event.surface_position);
        if event.phase != PenPhase::Cancel && (!p.x.is_finite() || !p.y.is_finite()) {
            return Err("Invalid canvas point".into());
        }
        if self.object_tool_pen(event, p, false)? { return Ok(()); }
        if let Some(moving) = &mut self.content_bounds.moving {
            match event.phase {
                PenPhase::Move | PenPhase::Up => { moving.latest = Some((event, p)); return Ok(()); }
                PenPhase::Cancel => { self.cancel_content_bounds(); return Ok(()); }
                PenPhase::Down => { self.cancel_content_bounds(); }
                PenPhase::Hover => return Ok(()),
            }
        }
        if self.tonal_active() {return self.tonal_pen(event,p);}
        if self.refining_edge() {return self.selection_brush_pen(event);}
        if let LayerCanvasTool::Selection { kind } = self.layer_interaction.tool {
            return self.selection_pen(event, p, kind);
        }
        if self.layer_interaction.tool == LayerCanvasTool::Transform || self.operation.moving_pixels() || self.operation.moving_layer() {
            return self.transform_pen(event, p);
        }
        if self.layer_interaction.tool == LayerCanvasTool::Crop {
            return self.crop_pen(event, p);
        }
        if event.phase == PenPhase::Down && self.layer_interaction.tool == LayerCanvasTool::Move {
            if let Some(reason) = self.move_refusal() {
                self.notify(reason.to_string());
                return Ok(());
            }
            if self.moves_selected_pixels() || !matches!(self.engine.document().working.target, Some(SourceTarget::Coverage(_))) {
                return self.begin_move_transform(p, self.move_leaves_copy());
            }
        }
        match event.phase {
            PenPhase::Down => {
                self.layer_interaction.path.clear();
                let doc = self.engine.document();
                let id = doc.working.occurrence.ok_or("Unknown layer")?;
                let layer = doc.scene().occurrence(id).ok_or("Unknown layer")?;
                if doc.is_locked(id) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
                match self.layer_interaction.tool {
                    LayerCanvasTool::Figure { .. } | LayerCanvasTool::LassoFill if self.vector_figure_layer().is_some() => (),
                    LayerCanvasTool::Figure { .. } | LayerCanvasTool::LassoFill if self.editing_vector_layer().is_some() => {
                        self.notify(self.localization().text(MessageId::COMMANDS_PATHS_NEED_A_COLOR).to_string());
                        return Ok(());
                    }
                    LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::Gradient { .. } | LayerCanvasTool::Figure { .. }
                        if doc.drawing_content().is_none() && self.selection_masks.target().is_none() && !self.vector_tool_accepts() =>
                    {
                        self.notify_drawing_refusal();
                        return Ok(());
                    }
                    _ => (),
                }
                self.layer_interaction.original =
                    (self.layer_interaction.tool == LayerCanvasTool::Move).then(|| (id, layer.clone()));
                self.layer_interaction.fill_texture = matches!(self.layer_interaction.tool, LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::Gradient { .. }).then(|| self.capture_fill_texture());
                self.layer_interaction.symmetry = self.working_symmetry();
                let start = if let LayerCanvasTool::Figure { shape, .. } = self.layer_interaction.tool {
                    self.begin_shape_drag(p, shape == FigureShape::Line)
                } else {
                    p
                };
                self.layer_interaction.path.push(start);
                if self.layer_interaction.tool == LayerCanvasTool::Select && let Some(distance) = self.lasso_snap_distance() {
                    let map = self.lasso_down_outline_map();
                    self.region_tools.lines.begin_hand(start, distance, self.engine.document().composition().size, map);
                    self.sync_outline_map();
                }
            }
            PenPhase::Move | PenPhase::Up => {
                if self.layer_interaction.path.is_empty() {
                    return Ok(());
                }
                if matches!(
                    self.layer_interaction.tool,
                    LayerCanvasTool::Gradient { .. } | LayerCanvasTool::Figure { .. }
                ) && self.layer_interaction.path.len() == 2
                {
                    self.layer_interaction.path[1] = p;
                } else {
                    self.layer_interaction.path.push(p);
                }
                if matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { .. }) {
                    self.update_shape_drag(p, self.interaction.modifiers.shift, event.phase == PenPhase::Up);
                }
                if self.layer_interaction.tool == LayerCanvasTool::Move {
                    let start = self.layer_interaction.path[0];
                    let (id, original) = self.layer_interaction.original.as_ref().unwrap().clone();
                    let rollback = self.occurrence_change(id, original.clone())?;
                    let mut candidate = self.engine.document().clone();
                    candidate.apply(rollback.clone()).map_err(error)?;
                    let targets: Vec<_> = candidate.layer_subtrees(&[id]).into_iter().flat_map(|h| {
                        let scene = candidate.scene();
                        scene.source_target(h).into_iter().chain(scene.mask(h).map(|(mask, _)| SourceTarget::Coverage(mask.source)))
                    }).collect();
                    let planned = (|| {
                        let delta = layer_core::offsets::rounded(Point { x: p.x - start.x, y: p.y - start.y }).ok_or("The layer would move beyond the editor's range")?;
                        let edit = candidate.move_target_edit(delta).map_err(error)?;
                        candidate.apply(edit.clone()).map_err(error)?;
                        candidate.validate_paint_extents(&targets, layer_core::ProjectLimits::default()).map_err(error)?;
                        Ok::<_, String>(edit)
                    })();
                    let edit = match planned {
                        Ok(edit) => edit,
                        Err(cause) if event.phase == PenPhase::Up => {
                            self.notify(cause);
                            candidate = self.engine.document().clone();
                            self.occurrence_change(id, candidate.scene().occurrence(id).ok_or("Unknown layer")?.clone())?
                        }
                        Err(cause) => return Err(cause),
                    };
                    let moved = candidate.scene().occurrence(id) != Some(&original);
                    let edit = if moved && event.phase == PenPhase::Up {
                        let mut edits = vec![edit];
                        edits.extend(candidate.paint_extent_plan(&targets, layer_core::ProjectLimits::default()).map_err(error)?);
                        Edit::Batch(edits)
                    } else { edit };
                    if event.phase == PenPhase::Up || candidate.artwork != self.engine.document().artwork {
                        if self.engine.document().scene().occurrence(id) != Some(&original) {
                            self.engine.preview_edit(rollback).map_err(error)?;
                        }
                        if moved {
                            if event.phase == PenPhase::Up { self.layer_edit(edit)?; }
                            else { self.engine.preview_edit(edit).map_err(error)?; }
                        }
                    }
                }
                if event.phase == PenPhase::Up {
                    if matches!(self.layer_interaction.tool, LayerCanvasTool::Figure { .. }) {
                        let result = self.commit_figure();
                        self.rulers.shape_drag = None;
                        self.layer_interaction.path.clear();
                        result?;
                    }
                    if let LayerCanvasTool::Gradient {..}=self.layer_interaction.tool {
                        let start=self.layer_interaction.path[0];
                        if start!=p {self.gradient_fill(start,p)?;}
                    }
                    if matches!(
                        self.layer_interaction.tool,
                        LayerCanvasTool::Select | LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. }
                    ) {
                        let mut points = std::mem::take(&mut self.layer_interaction.path);
                        points.dedup();
                        // A click (including repeated stationary samples) does
                        // not enclose an area or replace the current selection.
                        if points.len() < 3 {
                            self.region_tools.lines.drop_open();
                        } else if !self.end_snapped_hand(&points) {
                            let selection = Selection::polygon(points).map_err(error)?;
                            if self.layer_interaction.tool == LayerCanvasTool::Select {
                                self.commit_tool_selection(selection)?;
                            } else if matches!(self.layer_interaction.tool, LayerCanvasTool::EncloseFill { .. }) {
                                self.enclose_fill(self.repeated_selection(selection));
                            } else if let Some(layer) = self.vector_figure_layer() {
                                self.lasso_fill_path(layer, &selection)?;
                            } else {
                                self.fill_selection(self.repeated_selection(selection))?;
                            }
                        }
                    }
                    self.layer_interaction.path.clear();
                    self.layer_interaction.original = None;
                    self.layer_interaction.fill_texture = None;
                    self.sync_outline_map();
                }
            }
            PenPhase::Cancel => {
                self.cancel_layer_gesture()?;
            }
            PenPhase::Hover => {}
        }
        if !matches!(event.phase, PenPhase::Move | PenPhase::Hover) {
            self.layer_interaction.changed = true;
        }
        Ok(())
    }

    /// Cancel the contact in progress. An open transform or placement session
    /// survives; only its current handle drag is rolled back.
    pub(super) fn cancel_layer_contact(&mut self) -> Result<bool, String> {
        if !self.live_pen_contact() && !self.finger.has_contact() && self.finger.raw.is_none() && self.owes_edit() {
            return Ok(false);
        }
        if self.objects.placing() {
            return if self.objects.dragging() { self.finish_object_gesture(false) } else { Ok(false) };
        }
        if self.operation.active() {
            return self.cancel_transform_drag();
        }
        self.cancel_layer_gesture()
    }

    pub(super) fn cancel_layer_gesture(&mut self) -> Result<bool, String> {
        if self.cancel_selection_contact() { return Ok(true); }
        let tonal=self.cancel_tonal();
        let typing_press = self.take_back_letters()? || self.typing.cancel_press();
        let sweep = self.cancel_visibility_sweep()?;
        let transform = self.cancel_object_interaction()? || self.cancel_transform()? || self.cancel_vector_move() | self.cancel_vector_path() | self.cancel_vector_points() | self.cancel_vector_correct();
        if transform { self.typing.clear_taps(); }
        self.cancel_ruler_gesture();
        let matching = self.cancel_match_picture();
        let prompt = self.cancel_perspective_prompt() | self.cancel_text_path_choice() | self.cancel_balloon_pick();
        let shape_drag = self.rulers.shape_drag.take().is_some();
        let selection = self.selection_tools.cancel();
        let answering = self.region_tools.lines.waiting();
        let region = !answering && self.region_tools.cancellable();
        self.region_tools.lines.drop_open();
        if !answering { self.abandon_region(); }
        self.restore_fill_cancel();
        self.layer_interaction.fill_texture = None;
        if self.layer_interaction.path.is_empty() {
            return Ok(tonal || selection || region || transform || typing_press || sweep || matching || prompt || shape_drag);
        }
        self.cancel_mask_move()?;
        self.layer_interaction.path.clear();
        self.layer_interaction.changed = true;
        Ok(true)
    }

    pub(super) fn cancel_mask_move(&mut self) -> Result<bool, String> {
        let Some((id, original)) = self.layer_interaction.original.take() else { return Ok(false) };
        self.engine.preview_edit(self.occurrence_change(id, original)?).map_err(error)?;
        self.layer_interaction.path.clear();
        self.layer_interaction.changed = true;
        Ok(true)
    }

    pub(super) fn fill_selection(&mut self, selection: Selection) -> Result<(), String> {
        self.paint_operation(
            Some(selection),
            self.fill_operation(),
            &[self.state.colors.definition()],
        )
    }

    pub(super) fn capture_fill_texture(&self) -> layer_core::FillTexture {
        let doc = self.engine.document();
        layer_core::FillTexture { strength: self.region_tools.texture_strength,
            paper: doc.nearest_paper_binding(doc.drawing_content()) }
    }

    fn fill_texture(&self) -> layer_core::FillTexture {
        self.layer_interaction.fill_texture.clone().unwrap_or_else(|| self.capture_fill_texture())
    }

    pub(super) fn fill_operation(&self) -> layer_core::RasterOperationKind {
        let brush = self.engine.brush();
        let mut color = brush.color_rgba_linear;
        color[3] *= brush.opacity;
        layer_core::RasterOperationKind::Fill { edges: None, underfill: None,
            texture: self.fill_texture(),
            color,
            alpha_locked: self
                .engine
                .document()
                .drawing_content().and_then(|target| self.engine.document().target_owner(target))
                .and_then(|id| self.engine.document().scene().occurrence(id)).is_some_and(|l| l.alpha_locked),
        }
    }

    fn gradient_fill(&mut self,start:Point,end:Point)->Result<(),String> {
        let gradient=self.tool_gradient();
        let shape=self.layer_interaction.gradient.shape;
        let reverse=false;
        if let Some(target)=self.selection_masks.target() {
            let stops=gradient.stops.iter().map(|stop|layer_core::ScalarGradientStop {position:stop.position,
                value:if self.grayscale_masks() {selection_masks::mask_gray(stop.color)} else {1.},opacity:stop.color.rgba[3]}).collect();
            return self.queue_mask_gradient(target,layer_render::SelectionGradient {start,end,shape,reverse,
                gradient:layer_core::ScalarGradient {stops}});
        }
        let doc=self.engine.document();
        let target=doc.drawing_content().ok_or("Select a drawing layer")?;
        let colors:Vec<_>=gradient.stops.iter().map(|stop|stop.color).collect();
        let kind=layer_core::RasterOperationKind::Gradient {texture:self.fill_texture(),start,end,gradient,shape,reverse,
            opacity:self.state.brush.opacity,alpha_locked:doc.target_owner(target).and_then(|id|doc.scene().occurrence(id)).is_some_and(|layer|layer.alpha_locked)};
        self.paint_operation(doc.working.selection.clone(),kind,&colors)
    }

    pub(super) fn fill_seed_point(&self,target:SourceTarget,point:Point)->Point {
        let offset=layer_core::offsets::point(self.engine.document().target_offset(target).map(|value|-value));
        Point {x:point.x+offset.x,y:point.y+offset.y}
    }
    pub(super) fn paint_operation_data(&self,selection:Option<Selection>,mut kind:layer_core::RasterOperationKind)
        ->Result<(SourceTarget,layer_core::RasterOperation),String> {
        let id = self.engine.document().drawing_content().ok_or("Select a drawing layer")?;
        let owner = self.engine.document().target_owner(id).ok_or("Unknown layer")?;
        let layer = self.editable_layer(occurrence_token(owner))?;
        if layer.kind() != LayerKind::Paint {
            return Err("Select a paint layer's content to fill".into());
        }
        let to_local = layer_core::offsets::point(self.engine.document().target_offset(id).map(|v| -v));
        if let layer_core::RasterOperationKind::Fill { underfill: Some(selection), .. } = &mut kind {
            *selection = selection.translated(to_local);
        }
        if let layer_core::RasterOperationKind::Fill {edges:Some(edges),..}=&mut kind {
            edges.position=self.fill_seed_point(id,edges.position);
        }
        let placement = if matches!(kind,layer_core::RasterOperationKind::Gradient {..}) { layer_core::Affine::translation(to_local) } else { layer_core::Affine::IDENTITY };
        let coverage = self.selection_coverage(id, selection)?;
        Ok((id,layer_core::RasterOperation {placement,coverage,kind}))
    }
    pub(super) fn selection_coverage(&self, id: SourceTarget, selection: Option<Selection>) -> Result<CoverageSnapshot, String> {
        let doc = self.engine.document();
        let mut coverage = CoverageSnapshot::reveal_all(doc.artwork.coverage.next_handle(), doc.target_extent(id), [0; 2]);
        let [w, h] = doc.composition().size.map(|v| v as f32);
        let hidden = doc.target_extent(id) != doc.composition().size || doc.target_offset(id) != [0; 2];
        let selection = match selection {
            None if hidden => Some(
                Selection::polygon([[0., 0.], [w, 0.], [w, h], [0., h]].map(|[x, y]| Point { x, y }).to_vec())
                    .map_err(error)?,
            ),
            selection => selection,
        };
        if let Some(selection) = selection {
            let to_local = layer_core::offsets::point(doc.target_offset(id).map(|v| -v));
            coverage.source.default_coverage = f32::from(selection.inverted);
            coverage.selection = Some(selection.translated(to_local));
        }
        Ok(coverage)
    }

    pub(super) fn paint_operation(
        &mut self,
        selection: Option<Selection>,
        kind: layer_core::RasterOperationKind,
        colors: &[layer_core::color::RgbColor],
    ) -> Result<(), String> {
        self.paint_operations(vec![(selection, kind)], colors)
    }
    pub(super) fn stored_operations(&mut self, areas: Vec<(Option<Selection>, layer_core::RasterOperationKind)>) -> Result<Vec<(SourceTarget, layer_core::RasterOperation)>, String> {
        areas.into_iter().map(|(selection, kind)| {
            let (id, mut operation) = self.paint_operation_data(selection, kind)?;
            operation.coverage.target = self.engine.allocate_coverage_handle();
            operation.coverage.use_.source = operation.coverage.target;
            Ok((id, operation))
        }).collect()
    }
    pub(super) fn paint_operations(
        &mut self,
        areas: Vec<(Option<Selection>, layer_core::RasterOperationKind)>,
        colors: &[layer_core::color::RgbColor],
    ) -> Result<(), String> {
        let operations = self.stored_operations(areas)?;
        let paints = operations.iter().any(|(_, operation)| match &operation.kind {
            layer_core::RasterOperationKind::Fill { color, .. } => color[3] > 0.,
            layer_core::RasterOperationKind::Gradient { gradient, opacity, .. } => {
                *opacity>0. && gradient.stops.iter().any(|stop| stop.color.rgba[3]>0.)
            }
            layer_core::RasterOperationKind::Figure(figure) => {
                !figure.erase && figure.colors.iter().any(|c| c[3] > 0.)
            }
            _ => false,
        });
        self.engine.insert_with_operations(Vec::new(), operations, None).map_err(error)?;
        if paints {
            for color in colors.iter().rev() {
                self.state.color_library.record_use(*color);
            }
        }
        self.layer_interaction.changed = true;
        Ok(())
    }

    pub fn append_layer_overlay(&self, segments: &mut Vec<layer_render::CursorSegment>) {
        self.append_navigation_overlay(segments);
        self.append_ruler_overlay(segments);
        self.append_transform_overlay(segments);
        self.append_object_overlay(segments);
        if self.text_shape.is_some() { self.append_text_shape_overlay(segments); } else { self.append_vector_move_overlay(segments); }
        self.append_vector_path_overlay(segments);
        self.append_vector_points_overlay(segments);
        self.append_vector_correct_overlay(segments);
        self.append_text_path_overlay(segments);
        self.append_balloon_overlay(segments);
        self.append_text_overlay(segments);
        self.append_crop_overlay(segments);
        self.append_clone_overlay(segments);
        self.append_filter_handle_overlay(segments);
        self.append_last_stroke_overlay(segments);
        let transform = self.document_to_logical();
        let mut path = |points: &[Point], closed: bool, affine: layer_core::Affine| {
            let mut distance = 0.;
            for (a, b) in points
                .iter()
                .zip(points.iter().cycle().skip(1))
                .take(if closed {
                    points.len()
                } else {
                    points.len().saturating_sub(1)
                })
            {
                let from = transform(affine.map(*a));
                let to = transform(affine.map(*b));
                segments.push(layer_render::CursorSegment {
                    from,
                    to,
                    distance,
                    marker: 0.,
                    scale: 1.,
                });
                distance += (to[0] - from[0]).hypot(to[1] - from[1]);
            }
        };
        if !self.selection_brush_active() && self.selection_masks.target().is_none()
            && (self.selection_tools.options.display.outline || self.operation.outline())
            && let Some(selection) = self.engine.display_selection() {
            for contour in selection.contours() {
                path(contour, true, selection.affine);
            }
        }
        for (outline, symmetry) in self.region_tools.lines.waiting_outlines() {
            for copy in layer_core::SymmetryCopy::all(symmetry) { path(&outline, true, copy.affine()); }
        }
        if matches!(
            self.layer_interaction.tool,
            LayerCanvasTool::Select | LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. }
        ) {
            let hand = self.snapped_hand_outline();
            for copy in layer_core::SymmetryCopy::all(self.layer_interaction.symmetry) { path(&hand, false, copy.affine()); }
        }
        let outline = self.selection_outline();
        if !outline.is_empty() {
            for copy in layer_core::SymmetryCopy::all(self.layer_interaction.symmetry) { path(&outline, true, copy.affine()); }
        }
        if let Some(figure) = self.current_figure() {
            let guide = self.figure_guide(&figure);
            let offset = self
                .engine
                .document()
                .working.occurrence.map(|id| layer_core::offsets::point(self.engine.document().layer_offset(id))).unwrap_or_default();
            for copy in layer_core::SymmetryCopy::all(figure.symmetry) {
                path(&guide, figure.shape != FigureShape::Line, copy.affine().then(layer_core::Affine::translation(offset)));
            }
        }
        if let LayerCanvasTool::Gradient { shape } = self.layer_interaction.tool
            && let Some(&start) = self.layer_interaction.path.first()
        {
            let start_is_center = !matches!(shape, layer_core::GradientShape::Linear);
            if let Some(&end) = self.layer_interaction.path.get(1) {
                super::filter_handles::append_gradient_axis_overlay(
                    segments,
                    transform(start),
                    transform(end),
                    None,
                    start_is_center,
                );
            } else {
                super::filter_handles::append_handle_marker(segments, transform(start), start_is_center);
            }
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    #[test]
    fn image_drop_destinations_use_panel_tokens_and_reserve_zero_for_quick_mask() {
        let destination = ImageLayerDestination { target: OccurrenceHandle::from_index(0), position: LayerDropPosition::Above };
        let value = serde_json::to_value(destination).unwrap();
        assert_eq!(value, serde_json::json!({"target":1,"position":"above"}));
        assert_eq!(serde_json::from_value::<ImageLayerDestination>(value).unwrap(), destination);
        assert!(serde_json::from_value::<ImageLayerDestination>(serde_json::json!({"target":0,"position":"above"})).is_err());
    }
}
