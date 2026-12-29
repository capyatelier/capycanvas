use super::*;
use crate::authored::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerLock {
    Editing,
    Position,
    Pixels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingRefusal {
    NoLayer,
    Locked,
    BaseLocked,
    Group,
    SelectionLayer,
    EffectWithoutBase,
    Fill,
    /// Content tools draw on artwork, and the layer's mask is being edited.
    Mask,
    EffectMask,
    Object,
    Vector,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CoverageSnapshot {
    pub target: CoverageHandle,
    pub source: CoverageSource,
    pub selection: Option<Selection>,
    pub use_: MaskUse,
}
impl CoverageSnapshot {
    pub fn reveal_all(target: CoverageHandle, domain: [u32; 2], offset: [i64; 2]) -> Self {
        Self {
            target,
            source: CoverageSource { domain, raster: Default::default(), default_coverage: 1., operations: Arc::default() },
            selection: None,
            use_: MaskUse { source: target, enabled: true, linked: true, inverted: false, offset },
        }
    }
    pub fn validate(&self) -> Result<(), DocumentError> {
        self.source.validate()?;
        self.use_.validate()?;
        if let Some(selection) = &self.selection {
            selection.validate()?;
        }
        if self.target != self.use_.source {
            return Err(DocumentError::InvalidLayerOperation("Coverage target differs from its use"));
        }
        Ok(())
    }
}
impl CoverageSource {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if self.domain.contains(&0)
            || self.domain.iter().any(|v| *v > MAX_EXTENT)
            || !self.default_coverage.is_finite()
            || !(0. ..=1.).contains(&self.default_coverage)
        {
            return Err(DocumentError::InvalidLayerOperation("Invalid mask value"));
        }
        for op in self.operations.iter() {
            if !matches!(op.kind, RasterOperationKind::Transform(_) | RasterOperationKind::Coverage | RasterOperationKind::Bake { .. } | RasterOperationKind::Erase { alpha_locked: false }) {
                return Err(DocumentError::InvalidLayerOperation("Unsupported mask operation"));
            }
            op.validate(self.domain)?;
        }
        Ok(())
    }
}
impl MaskUse {
    pub fn validate(&self) -> Result<(), DocumentError> {
        if !crate::offsets::admitted(self.offset) {
            return Err(DocumentError::InvalidLayerOperation("Invalid mask value"));
        }
        Ok(())
    }
    pub fn set_linked(&mut self, linked: bool, owner: &Occurrence) -> Result<(), DocumentError> {
        if self.linked == linked {
            return Ok(());
        }
        let offset = if linked { crate::offsets::checked_sub(self.offset, owner.offset) } else { crate::offsets::checked_add(self.offset, owner.offset) }
            .ok_or(DocumentError::InvalidLayerOperation("Invalid mask value"))?;
        let next = Self { linked, offset, ..self.clone() };
        next.validate()?;
        *self = next;
        Ok(())
    }
}
impl Occurrence {
    pub fn shifted(&self, shift: [i64; 2]) -> Result<Self, DocumentError> {
        let out_of_range = || DocumentError::InvalidLayerOperation("A layer offset exceeds the editor's range");
        let mut occurrence = self.clone();
        let positioned = self.positioned();
        if positioned {
            occurrence.offset = crate::offsets::checked_add(occurrence.offset, shift).ok_or_else(out_of_range)?;
        }
        if let Some(mask) = occurrence.mask.as_mut().filter(|mask| !positioned || !mask.linked) {
            mask.offset = crate::offsets::checked_add(mask.offset, shift).ok_or_else(out_of_range)?;
        }
        Ok(occurrence)
    }
}

pub fn isolated_scope(scene: SceneView<'_>, mut parent: Option<OccurrenceHandle>) -> Option<OccurrenceHandle> {
    while let Some(h) = parent {
        if scene.includes(h) && !scene.occurrence(h).is_some_and(|o| o.passes_through()) {
            break;
        }
        parent = scene.evaluation_parent(h);
    }
    parent
}
pub fn descends_from(scene: SceneView<'_>, handle: OccurrenceHandle, scope: Option<OccurrenceHandle>) -> bool {
    let Some(scope) = scope else {
        return true;
    };
    let mut parent = scene.parent(handle);
    while let Some(h) = parent {
        if h == scope {
            return true;
        }
        parent = scene.parent(h);
    }
    false
}
pub fn layer_is_visible(scene: SceneView<'_>, handle: OccurrenceHandle) -> bool {
    scene.visible(handle)
}
pub(crate) fn backdrop_contains(scene:SceneView<'_>,handle:OccurrenceHandle,member:OccurrenceHandle)->bool {
    if !scene.includes(member){return false;}
    let mut root=member;
    loop {
        let mut own=handle;
        loop {
            if scene.evaluation_parent(root)==scene.evaluation_parent(own){return scene.position(root)>scene.position(own);}
            let Some(group)=scene.evaluation_parent(own) else{break;};
            if !scene.occurrence(group).is_some_and(|o|o.passes_through()){break;}
            own=group;
        }
        let Some(parent)=scene.evaluation_parent(root) else{return false;};root=parent;
    }
}
pub fn backdrop_layers(scene: SceneView<'_>, handle: OccurrenceHandle) -> Vec<OccurrenceHandle> {
    scene.order().iter().copied().filter(|h|backdrop_contains(scene,handle,*h)).collect()
}
pub(crate) fn local_input_contains(scene:SceneView<'_>,handle:OccurrenceHandle,owner:OccurrenceHandle,member:OccurrenceHandle)->bool {
    member==owner||descends_from(scene,member,Some(owner))||scene.effect_owner(member)==Some(owner)&&scene.position(member)>scene.position(handle)
}
pub fn composite_input_scope(scene: SceneView<'_>, handle: OccurrenceHandle) -> Option<OccurrenceHandle> {
    if let Some(owner)=scene.effect_owner(handle){Some(owner)} else {isolated_scope(scene, scene.evaluation_parent(handle))}
}
pub fn composite_input_layers(scene: SceneView<'_>, handle: OccurrenceHandle) -> Vec<OccurrenceHandle> {
    let Some(o)=scene.occurrence(handle) else{return Vec::new();};
    if let Some(owner)=scene.effect_owner(handle) {
        return scene.order().iter().copied().filter(|h|scene.includes(*h)&&local_input_contains(scene,handle,owner,*h)&&scene.occurrence(*h).is_some_and(|o|o.is_artwork())).collect();
    }
    if o.kind()==LayerKind::Group {
        return scene.order().iter().copied().filter(|h|scene.includes(*h)&&scene.occurrence(*h).is_some_and(|o|o.is_artwork())&&descends_from(scene,*h,Some(handle))).collect();
    }
    if !scene.effect(handle).is_some_and(|e|e.program.kind==EffectKind::Adjustment){return Vec::new();}
    backdrop_layers(scene,handle).into_iter().filter(|h|scene.occurrence(*h).is_some_and(|o|o.is_artwork())).collect()
}
/// How a layer combines with the pixels below it. The discriminant is the
/// renderer's mode code and the flat `ALL` order; documents store the name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[repr(u32)]
pub enum LayerBlend {
    #[default]
    Normal = 0,
    Multiply = 1,
    Screen = 2,
    Add = 3,
    Overlay = 4,
    SoftLight = 5,
    Color = 6,
    Darken = 7,
    Lighten = 8,
    ColorBurn = 9,
    LinearBurn = 10,
    ColorDodge = 11,
    HardLight = 12,
    VividLight = 13,
    LinearLight = 14,
    PinLight = 15,
    HardMix = 16,
    Difference = 17,
    Exclusion = 18,
    Subtract = 19,
    Divide = 20,
    Hue = 21,
    Saturation = 22,
    Luminosity = 23,
    /// Groups only: the group's layers composite onto the layers below it, as
    /// if they were not grouped, and its opacity and mask fade between that
    /// result and what lies below.
    PassThrough = 24,
    AddGlow = 25,
    GlowDodge = 26,
    DarkerColor = 27,
    LighterColor = 28,
}
/// The operands a blend mode is defined on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendRange {
    /// Defined for extended float values.
    Unbounded,
    /// Defined on [0, 1]; operands are clamped, and float documents do not
    /// offer the mode.
    Unit,
}
/// The values a document's layers combine on. Layer pixels stay linear; in
/// Perceptual documents the composite holds the document's encoded values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum BlendSpace {
    #[default]
    Linear,
    Perceptual,
}
impl BlendSpace {
    pub const ALL: [Self; 2] = [Self::Perceptual, Self::Linear];
    pub fn label(self) -> &'static str {
        match self {
            Self::Perceptual => "Perceptual",
            Self::Linear => "Linear light",
        }
    }
    pub fn description(self) -> &'static str {
        match self {
            Self::Perceptual => "Like Photoshop and Clip Studio Paint",
            Self::Linear => "Physically based",
        }
    }
    /// Why a document of this depth cannot blend perceptually.
    pub fn unavailable_reason(depth: color::SampleDepth) -> Option<&'static str> {
        depth.is_float().then_some("Float documents blend in linear light")
    }
    /// The space a document of `depth` uses when this one is chosen.
    pub fn for_depth(self, depth: color::SampleDepth) -> Self {
        if depth.is_float() { Self::Linear } else { self }
    }
    /// Premultiplied linear `rgba` as the composite of this space holds it,
    /// with the transfer curve of `rgb`.
    pub fn composite(self, rgb: color::RgbSpace, rgba: [f32; 4]) -> [f32; 4] {
        if self == Self::Linear || rgba[3] <= 0. {
            return rgba;
        }
        let a = rgba[3];
        let encode = |c: f32| (rgb.encode(f64::from(c / a)) * f64::from(a)) as f32;
        [encode(rgba[0]), encode(rgba[1]), encode(rgba[2]), a]
    }
}
impl LayerBlend {
    pub const ALL: [Self; 29] = [
        Self::Normal,
        Self::Multiply,
        Self::Screen,
        Self::Add,
        Self::Overlay,
        Self::SoftLight,
        Self::Color,
        Self::Darken,
        Self::Lighten,
        Self::ColorBurn,
        Self::LinearBurn,
        Self::ColorDodge,
        Self::HardLight,
        Self::VividLight,
        Self::LinearLight,
        Self::PinLight,
        Self::HardMix,
        Self::Difference,
        Self::Exclusion,
        Self::Subtract,
        Self::Divide,
        Self::Hue,
        Self::Saturation,
        Self::Luminosity,
        Self::PassThrough,
        Self::AddGlow,
        Self::GlowDodge,
        Self::DarkerColor,
        Self::LighterColor,
    ];
    /// Menu groups in Photoshop's order: Pass Through and Normal, darken,
    /// lighten, contrast, inversion and component modes.
    pub const MENU: [&'static [Self]; 6] = [
        &[Self::PassThrough, Self::Normal],
        &[Self::Darken, Self::Multiply, Self::ColorBurn, Self::LinearBurn, Self::DarkerColor],
        &[Self::Lighten, Self::Screen, Self::ColorDodge, Self::GlowDodge, Self::Add, Self::AddGlow, Self::LighterColor],
        &[Self::Overlay, Self::SoftLight, Self::HardLight, Self::VividLight, Self::LinearLight, Self::PinLight, Self::HardMix],
        &[Self::Difference, Self::Exclusion, Self::Subtract, Self::Divide],
        &[Self::Hue, Self::Saturation, Self::Color, Self::Luminosity],
    ];
    pub fn code(self) -> u32 {
        self as u32
    }
    pub fn from_code(code: u32) -> Option<Self> {
        Self::ALL.get(usize::try_from(code).ok()?).copied()
    }
    pub fn range(self) -> BlendRange {
        match self {
            Self::Overlay
            | Self::SoftLight
            | Self::HardLight
            | Self::ColorBurn
            | Self::ColorDodge
            | Self::GlowDodge
            | Self::VividLight
            | Self::HardMix
            | Self::Exclusion => BlendRange::Unit,
            _ => BlendRange::Unbounded,
        }
    }
    /// Whether a layer of this kind, in a document of this depth, offers the
    /// mode in its menus.
    pub fn offered(self, kind: LayerKind, float: bool) -> bool {
        (!float || self.range() == BlendRange::Unbounded) && (self != Self::PassThrough || kind == LayerKind::Group)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Multiply => "Multiply",
            Self::Screen => "Screen",
            Self::Add => "Add",
            Self::Overlay => "Overlay",
            Self::SoftLight => "Soft Light",
            Self::Color => "Color",
            Self::Darken => "Darken",
            Self::Lighten => "Lighten",
            Self::ColorBurn => "Color Burn",
            Self::LinearBurn => "Linear Burn",
            Self::ColorDodge => "Color Dodge",
            Self::HardLight => "Hard Light",
            Self::VividLight => "Vivid Light",
            Self::LinearLight => "Linear Light",
            Self::PinLight => "Pin Light",
            Self::HardMix => "Hard Mix",
            Self::Difference => "Difference",
            Self::Exclusion => "Exclusion",
            Self::Subtract => "Subtract",
            Self::Divide => "Divide",
            Self::Hue => "Hue",
            Self::Saturation => "Saturation",
            Self::Luminosity => "Luminosity",
            Self::PassThrough => "Pass Through",
            Self::AddGlow => "Add (Glow)",
            Self::GlowDodge => "Glow Dodge",
            Self::DarkerColor => "Darker Color",
            Self::LighterColor => "Lighter Color",
        }
    }
}
impl BrushBlendMode {
    pub fn layer_blend(self) -> Option<LayerBlend> {
        Some(match self {
            Self::Normal => LayerBlend::Normal,
            Self::Multiply => LayerBlend::Multiply,
            Self::Screen => LayerBlend::Screen,
            Self::Add => LayerBlend::Add,
            Self::Subtract => LayerBlend::Subtract,
            Self::Darken => LayerBlend::Darken,
            Self::Lighten => LayerBlend::Lighten,
            Self::Overlay => LayerBlend::Overlay,
            Self::Behind => return None,
            Self::SoftLight => LayerBlend::SoftLight,
            Self::Color => LayerBlend::Color,
            Self::ColorBurn => LayerBlend::ColorBurn,
            Self::LinearBurn => LayerBlend::LinearBurn,
            Self::ColorDodge => LayerBlend::ColorDodge,
            Self::HardLight => LayerBlend::HardLight,
            Self::VividLight => LayerBlend::VividLight,
            Self::LinearLight => LayerBlend::LinearLight,
            Self::PinLight => LayerBlend::PinLight,
            Self::HardMix => LayerBlend::HardMix,
            Self::Difference => LayerBlend::Difference,
            Self::Exclusion => LayerBlend::Exclusion,
            Self::Divide => LayerBlend::Divide,
            Self::Hue => LayerBlend::Hue,
            Self::Saturation => LayerBlend::Saturation,
            Self::Luminosity => LayerBlend::Luminosity,
            Self::Shade => return None,
            Self::DarkerColor => LayerBlend::DarkerColor,
            Self::LighterColor => LayerBlend::LighterColor,
        })
    }
}

impl From<BrushBlendMode> for LayerBlend {
    fn from(mode: BrushBlendMode) -> Self {
        mode.layer_blend().unwrap_or(Self::Normal)
    }
}

/// Transient raster commands retain source coverage until their GPU submission.
/// Raster revisions own the resulting pixels, undo states, and recovery data.
#[derive(Clone, Debug, PartialEq)]
pub struct RasterOperation {
    /// Figure/gradient coordinates to local pixels. Coverage is already local.
    pub placement: Affine,
    pub coverage: CoverageSnapshot,
    pub kind: RasterOperationKind,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegionEdges { #[default] LineMiddle, Exact, GrowShrink(i32) }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillAreas { #[default] Transparent, TransparentOrWhite, AnyColour }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FillTexture {
    pub strength: f32,
    pub paper: Option<crate::paper::PaperBinding>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct FillLine {
    pub snapshot: Arc<SceneSnapshot>,
    pub scope: SceneScope,
    pub fill_above: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct FillEdges {
    pub translucent_seed: bool,
    pub colour_on_solid: bool,
    pub snapshot: Arc<SceneSnapshot>,
    pub position: Point,
    pub tolerance: f32,
    pub lines: Vec<FillLine>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum RasterOperationKind {
    ApplyMask,
    /// Replaces a mask's pixels with the operation coverage.
    Coverage,
    /// Erases where the coverage is set: ApplyMask with complemented coverage.
    /// Alpha-locked content keeps its transparency, so nothing changes.
    Erase {
        alpha_locked: bool,
    },
    Transform(crate::ImageTransform),
    Figure(Figure),
    Fill {
        texture: FillTexture,
        color: [f32; 4],
        alpha_locked: bool,
        edges: Option<Box<FillEdges>>,
        underfill: Option<Selection>,
    },
    Gradient {
        texture: FillTexture,
        start: Point,
        end: Point,
        gradient: crate::GradientDefinition,
        shape: crate::GradientShape,
        reverse: bool,
        opacity: f32,
        alpha_locked: bool,
    },
    Bake {
        scene: Arc<SceneSnapshot>,
        scope: SceneScope,
        offset: Point,
    },
    FrequencyDetail {
        scene: Arc<SceneSnapshot>,
        scope: SceneScope,
        offset: Point,
        low: PaintHandle,
    },
}
impl RasterOperationKind {
    pub fn fill_texture(&self) -> Option<&FillTexture> {
        match self { Self::Fill { texture, .. } | Self::Gradient { texture, .. } => Some(texture), _ => None }
    }
}
impl FillTexture {
    fn valid(&self) -> bool {
        self.strength.is_finite() && (0. ..=2.).contains(&self.strength)
            && self.paper.as_ref().is_none_or(|paper| paper.surface.mapping.inverse().is_some() && paper.surface.texture.validate().is_ok())
    }
}
impl RasterOperation {
    /// Conservative affected area in layer coordinates. Inverted coverage and
    /// applying a mask can change pixels outside the selection's geometry.
    pub fn bounds(&self, extent: [u32; 2]) -> Rect {
        let mut bounds = match &self.kind {
            RasterOperationKind::Figure(figure) => self.placement.bounds(figure.bounds()),
            RasterOperationKind::Bake { scene, scope, offset } | RasterOperationKind::FrequencyDetail { scene, scope, offset, .. } => {
                crate::merge::bake_bounds(scene, scope, *offset, extent)
            }
            _ => Rect::from_extent(extent),
        };
        let clipped = match self.kind {
            RasterOperationKind::ApplyMask => false,
            RasterOperationKind::Coverage => true,
            _ => self.coverage.source.default_coverage == 0.0
                && !self.coverage.use_.inverted
                && self.coverage.source.raster.is_empty()
                && self.coverage.selection.as_ref().is_some_and(|s| !s.inverted),
        };
        if clipped && let Some(selection) = &self.coverage.selection {
            let selection = selection.translated(crate::offsets::point(self.coverage.use_.offset)).bounds();
            bounds.min.x = bounds.min.x.max(selection.min.x);
            bounds.min.y = bounds.min.y.max(selection.min.y);
            bounds.max.x = bounds.max.x.min(selection.max.x);
            bounds.max.y = bounds.max.y.min(selection.max.y);
        }
        if let RasterOperationKind::Transform(transform) = &self.kind { transform.affected_bounds(bounds) } else { bounds }
    }
    pub fn validate(&self, extent: [u32; 2]) -> Result<(), DocumentError> {
        if self.placement.inverse().is_none() {
            return Err(DocumentError::InvalidLayerOperation("Invalid paint operation placement"));
        }
        if let RasterOperationKind::Transform(transform) = &self.kind
            && !transform.fits_source_pages(transform.read_source(self.coverage.selection.as_ref(), Rect::from_extent(extent), extent), Rect::from_extent(extent))
        {
            return Err(DocumentError::InvalidLayerOperation(crate::affine::TOO_SQUEEZED));
        }
        if !self.coverage.source.operations.is_empty() && self.kind != RasterOperationKind::ApplyMask {
            return Err(DocumentError::InvalidLayerOperation("Nested coverage operations"));
        }
        self.coverage.validate()?;
        if self.coverage.selection.as_ref().is_some_and(|s| s.affine.inverse().is_none()) {
            return Err(DocumentError::InvalidLayerOperation("Invalid selection transform"));
        }
        // Paint is straight linear RGB, like BrushSnapshot. Portable colors can
        // leave the document gamut and HDR can exceed reference white. Only
        // coverage is a unit interval; native storage owns quantization/range.
        let color_ok = |c: &[f32; 4]| c.iter().all(|v| v.is_finite()) && (0.0..=1.0).contains(&c[3]);
        let valid = match &self.kind {
            RasterOperationKind::ApplyMask | RasterOperationKind::Erase { .. } => self.placement == Affine::IDENTITY,
            RasterOperationKind::Coverage => {
                self.placement == Affine::IDENTITY
                    && self.coverage.use_.offset == [0; 2]
                    && self.coverage.use_.enabled
                    && !self.coverage.use_.inverted
                    && self.coverage.source.raster.is_empty()
            }
            RasterOperationKind::Bake { offset, .. } => self.placement == Affine::IDENTITY && offset.x.is_finite() && offset.y.is_finite(),
            RasterOperationKind::FrequencyDetail { offset, .. } => {
                self.placement == Affine::IDENTITY
                    && offset.x.is_finite()
                    && offset.y.is_finite()
                    && self.coverage.source.default_coverage == 1.
                    && self.coverage.selection.is_none()
                    && self.coverage.source.raster.is_empty()
            }
            RasterOperationKind::Transform(transform) => {
                self.placement == Affine::IDENTITY
                    && transform.validate().is_ok()
                    && self.coverage.source.raster.is_empty()
                    && self.coverage.use_.offset == [0; 2]
                    && self.coverage.use_.enabled
                    && !self.coverage.use_.inverted
                    && if self.coverage.selection.is_some() {
                        self.coverage.source.default_coverage == 0.
                    } else {
                        self.coverage.source.default_coverage == 1.
                    }
            }
            RasterOperationKind::Figure(figure) => figure.valid(),
            RasterOperationKind::Fill { color, texture, underfill, .. } => color_ok(color) && texture.valid()
                && underfill.as_ref().is_none_or(|selection| selection.validate().is_ok()),
            RasterOperationKind::Gradient {
                start, end, gradient, opacity, texture, ..
            } => {
                [start.x, start.y, end.x, end.y]
                    .iter()
                    .all(|v| v.is_finite())
                    && start != end && (end.x-start.x).is_finite() && (end.y-start.y).is_finite()
                    && texture.valid() && gradient.validate().is_ok() && opacity.is_finite() && (0. ..=1.).contains(opacity)
            }
        };
        if valid { Ok(()) } else { Err(DocumentError::InvalidLayerOperation("Invalid paint operation")) }
    }
}

impl SceneView<'_> {
    pub fn relationship_roots(self, roots: &[OccurrenceHandle]) -> Vec<OccurrenceHandle> {
        let mut visited = BTreeSet::new();
        let mut pending = Vec::new();
        for &h in roots {
            if self.position(h).is_some() && visited.insert(h) {
                pending.push(h);
            }
        }
        let mut ordered = Vec::with_capacity(pending.len());
        while let Some(h) = pending.pop() {
            ordered.push((self.position(h).unwrap(), h));
            for next in self.attached(h) {
                if self.position(next).is_some() && visited.insert(next) {
                    pending.push(next);
                }
            }
        }
        ordered.sort_unstable_by_key(|&(pos, _)| pos);
        ordered.into_iter().map(|(_, h)| h).collect()
    }
    pub fn layer_subtrees(self, roots: &[OccurrenceHandle]) -> BTreeSet<OccurrenceHandle> {
        let mut members:BTreeSet<_>=roots.iter().copied().filter(|h|self.position(*h).is_some()).flat_map(|h|std::iter::once(h).chain(self.descendants(h))).collect();
        let effects:Vec<_>=members.iter().flat_map(|h|self.attached_effects(*h).iter().copied()).collect();
        members.extend(effects);
        members
    }
    pub fn composition_members(self,roots:&[OccurrenceHandle])->BTreeSet<OccurrenceHandle> {
        let scene=self;let mut members:BTreeSet<_>=roots.iter().copied().collect();
        loop {
            let count=members.len();members=self.layer_subtrees(&self.relationship_roots(&members.iter().copied().collect::<Vec<_>>()));
            for h in members.iter().copied().collect::<Vec<_>>() {
                if let Some(base)=scene.clipping_base(h){members.insert(base);}
                if let Some(owner)=scene.effect_owner(h){members.insert(owner);}
                if scene.effect(h).is_some_and(|e|e.program.kind==EffectKind::Adjustment) {members.extend(composite_input_layers(scene,h));}
            }
            if count==members.len(){break;}
        }
        for h in members.iter().copied().collect::<Vec<_>>() {let mut parent=scene.parent(h);while let Some(h)=parent{members.insert(h);parent=scene.parent(h);}}
        members
    }
    pub fn reference_leaves(self) -> Vec<OccurrenceHandle> {
        self.order().iter().copied().filter(|h| {
            if !self.visible(*h) || !self.occurrence(*h).is_some_and(|o| matches!(o.kind(), LayerKind::Paint | LayerKind::Object)) { return false; }
            let mut current = Some(*h);
            while let Some(h) = current { if self.occurrence(h).is_some_and(|o| o.reference) { return true; } current = self.parent(h); }
            false
        }).collect()
    }
    pub fn reference_scope(self)->SceneScope {SceneScope::Members(self.composition_members(&self.references().into_iter().collect::<Vec<_>>()).into_iter().collect::<Vec<_>>().into())}
}

impl Document {
    pub fn ordered_layers(&self) -> &[OccurrenceHandle] {
        self.scene().order()
    }
    pub fn layer_roots(&self, selected: &BTreeSet<OccurrenceHandle>) -> Vec<OccurrenceHandle> {
        let scene = self.scene();
        let mut roots: Vec<(usize, OccurrenceHandle)> = selected
            .iter()
            .copied()
            .filter_map(|h| {
                let pos = scene.position(h)?;
                let mut parent = scene.parent(h);
                while let Some(p) = parent {
                    if selected.contains(&p) {
                        return None;
                    }
                    parent = scene.parent(p);
                }
                Some((pos, h))
            })
            .collect();
        roots.sort_unstable_by_key(|&(pos, _)| pos);
        roots.into_iter().map(|(_, h)| h).collect()
    }
    pub fn selected_roots(&self) -> Vec<OccurrenceHandle> {
        let roots = self.layer_roots(&self.working.layer_selection);
        if roots.is_empty() { self.working.occurrence.into_iter().collect() } else { roots }
    }
    pub fn active_alone(&self) -> Option<OccurrenceHandle> {
        let active = self.working.occurrence?;
        (self.selected_roots().as_slice() == [active]).then_some(active)
    }
    pub fn relationship_roots(&self,roots:&[OccurrenceHandle])->Vec<OccurrenceHandle> {self.scene().relationship_roots(roots)}
    pub fn layer_subtrees(&self,roots:&[OccurrenceHandle])->BTreeSet<OccurrenceHandle> {self.scene().layer_subtrees(roots)}
    pub fn effect_target(&self,id:OccurrenceHandle)->Option<OccurrenceHandle> {
        self.attachment_target_below(id,false).filter(|h|self.scene().eligible_target(*h))
    }
    pub fn clipping_base(&self,id:OccurrenceHandle)->Option<OccurrenceHandle> {
        self.attachment_target_below(id,true).filter(|h|self.scene().eligible_target(*h))
    }
    pub fn clipping_stack_top(&self,id:OccurrenceHandle)->Option<OccurrenceHandle> {
        let scene=self.scene();scene.occurrence(id)?;let siblings=scene.children(scene.parent(id));let index=siblings.iter().position(|h|*h==id)?;
        Some(siblings[..index].iter().rev().copied().filter(|h|scene.occurrence(*h).is_some_and(|o|o.is_artwork())).take_while(|h|scene.occurrence(*h).is_some_and(|o|o.attachment!=crate::Attachment::None)).last().unwrap_or(id))
    }
    pub fn target_owner(&self, target: SourceTarget) -> Option<OccurrenceHandle> {
        self.scene().source_owner(target)
    }
    pub fn active_target(&self) -> Option<SourceTarget> {
        self.working.target
    }
    pub fn drawing_target(&self) -> Option<SourceTarget> {
        self.try_drawing_target().ok()
    }
    fn resolve_drawing_target(&self) -> Result<SourceTarget, (DrawingRefusal, Option<(LayerLock, OccurrenceHandle)>)> {
        let scene = self.scene();
        let active_id = self.working.occurrence.ok_or((DrawingRefusal::NoLayer, None))?;
        let mut id = active_id;
        let mut occurrence = scene.occurrence(id).ok_or((DrawingRefusal::NoLayer, None))?;
        let fill = scene.effect(id).is_some_and(|e| e.program.kind == EffectKind::Generator);
        if let Some(holder) = self.edit_lock_holder(id) {
            return Err((DrawingRefusal::Locked, Some((LayerLock::Editing, holder))));
        }
        if let Some(mask) = &occurrence.mask
            && (self.working.target == Some(SourceTarget::Coverage(mask.source)) || occurrence.kind() == LayerKind::Effect)
        {
            let target = SourceTarget::Coverage(mask.source);
            self.validate_content_write(target).map_err(|reason| (reason, None))?;
            return Ok(target);
        }
        if fill {
            let index = scene.position(id).ok_or((DrawingRefusal::NoLayer, None))?;
            id = scene.order()[..index].iter().rev().copied()
                .find(|h| scene.occurrence(*h).is_some_and(|o| o.is_artwork())).ok_or((DrawingRefusal::NoLayer, None))?;
            occurrence = scene.occurrence(id).ok_or((DrawingRefusal::NoLayer, None))?;
            if scene.parent(id).is_some() { return Err((DrawingRefusal::Group, None)); }
        }
        while occurrence.kind() == LayerKind::Effect {
            if scene.effect(id).is_some_and(|e| e.program.kind == EffectKind::Generator) {
                return Err((DrawingRefusal::Fill, None));
            }
            id = if occurrence.attachment == crate::Attachment::Effect {
                scene.effect_owner(id)
            } else {
                let siblings = scene.children(scene.parent(id));
                let index = siblings.iter().position(|h| *h == id).ok_or((DrawingRefusal::NoLayer, None))?;
                siblings[index + 1..].iter().copied().find(|h| scene.occurrence(*h).is_some_and(|o| o.is_artwork()))
            }
            .ok_or((DrawingRefusal::EffectWithoutBase, None))?;
            occurrence = scene.occurrence(id).ok_or((DrawingRefusal::NoLayer, None))?;
        }
        match occurrence.kind() {
            LayerKind::Paint => {
                if let Some(lock) = self.pixels_lock_holder(id) {
                    return Err((if id == active_id { DrawingRefusal::Locked } else { DrawingRefusal::BaseLocked }, Some(lock)));
                }
                let target = scene.source_target(id).ok_or((DrawingRefusal::NoLayer, None))?;
                self.validate_content_write(target).map_err(|reason| (reason, None))?;
                Ok(target)
            }
            LayerKind::Group => Err((DrawingRefusal::Group, None)),
            LayerKind::Object if matches!(occurrence.content, OccurrenceContent::Vector(_)) => Err((DrawingRefusal::Vector, None)),
            LayerKind::Object => Err((DrawingRefusal::Object, None)),
            LayerKind::Selection => Err((DrawingRefusal::SelectionLayer, None)),
            LayerKind::Effect => Err((DrawingRefusal::EffectWithoutBase, None)),
        }
    }
    pub fn try_drawing_target(&self) -> Result<SourceTarget, DrawingRefusal> {
        self.resolve_drawing_target().map_err(|(refusal, _)| refusal)
    }
    pub fn working_vector_layer(&self) -> Option<OccurrenceHandle> {
        let layer = self.working.occurrence.filter(|_| !matches!(self.working.target, Some(SourceTarget::Coverage(_))))?;
        self.scene().vector_layer(layer).map(|_| layer)
    }
    pub fn drawing_lock_holder(&self) -> Option<(LayerLock, OccurrenceHandle)> {
        self.resolve_drawing_target().err().and_then(|(_, lock)| lock)
    }
    pub fn drawing_content(&self) -> Option<SourceTarget> {
        self.try_drawing_content().ok()
    }
    pub fn try_drawing_content(&self) -> Result<SourceTarget, DrawingRefusal> {
        match self.try_drawing_target()? {
            target @ SourceTarget::Paint(_) => Ok(target),
            _ if matches!(self.working.target, Some(SourceTarget::Coverage(_))) => Err(DrawingRefusal::Mask),
            _ => Err(DrawingRefusal::EffectMask),
        }
    }
    pub fn drawing_refusal(&self) -> Option<DrawingRefusal> {
        self.try_drawing_content().err()
    }
    pub fn target_operations(&self, target: SourceTarget) -> Option<&[RasterOperation]> {
        match target {
            SourceTarget::Paint(h) => self.artwork.paint.get(h).map(|s| s.operations.as_slice()),
            SourceTarget::Coverage(h) => self.artwork.coverage.get(h).map(|s| s.operations.as_slice()),
            _ => None,
        }
    }
    pub fn target_operations_mut(&mut self, target: SourceTarget) -> Option<&mut Vec<RasterOperation>> {
        match target {
            SourceTarget::Paint(h) => self.artwork.paint.get_mut(h).map(|s| Arc::make_mut(&mut s.operations)),
            SourceTarget::Coverage(h) => self.artwork.coverage.get_mut(h).map(|s| Arc::make_mut(&mut s.operations)),
            _ => None,
        }
    }
    pub fn layer_offset(&self, id: OccurrenceHandle) -> [i64; 2] {
        self.scene().layer_origin(Some(id))
    }
    pub fn target_offset(&self, target: SourceTarget) -> [i64; 2] {
        self.scene().target_offset(target)
    }
    /// The map from a target's pixels to the document's.
    pub fn local_to_document(&self, target: SourceTarget) -> Affine {
        Affine::translation(crate::offsets::point(self.target_offset(target)))
    }
    pub fn target_extent(&self, target: SourceTarget) -> [u32; 2] {
        self.scene().target_extent(target)
    }
    pub fn edit_lock_holder(&self, id: OccurrenceHandle) -> Option<OccurrenceHandle> {
        let scene = self.scene();
        if scene.object_layer(id).is_some_and(|object| object.vector.is_some()) { return Some(id); }
        let mut current = Some(id);
        while let Some(h) = current {
            let o = scene.occurrence(h)?;
            if o.locked { return Some(h); }
            current = scene.parent(h);
        }
        None
    }
    pub fn own_position_lock_holder(&self, id: OccurrenceHandle) -> Option<OccurrenceHandle> {
        let scene = self.scene();
        let mut current = Some(id);
        while let Some(h) = current {
            let o = scene.occurrence(h)?;
            if o.position_locked { return Some(h); }
            current = scene.parent(h);
        }
        None
    }
    pub fn position_lock_holder(&self, id: OccurrenceHandle) -> Option<(LayerLock, OccurrenceHandle)> {
        if let Some(h) = self.edit_lock_holder(id) { return Some((LayerLock::Editing, h)); }
        self.own_position_lock_holder(id).map(|h| (LayerLock::Position, h))
    }
    pub fn pixels_lock_holder(&self, id: OccurrenceHandle) -> Option<(LayerLock, OccurrenceHandle)> {
        if let Some(h) = self.edit_lock_holder(id) { return Some((LayerLock::Editing, h)); }
        self.scene().occurrence(id).filter(|o| o.pixels_locked).map(|_| (LayerLock::Pixels, id))
    }
    pub fn transform_lock_holder(&self, id: OccurrenceHandle) -> Option<(LayerLock, OccurrenceHandle)> {
        self.pixels_lock_holder(id).or_else(|| self.position_lock_holder(id))
    }
    pub fn first_lock_holder(&self, roots: &[OccurrenceHandle], check: impl Fn(&Self, OccurrenceHandle) -> Option<(LayerLock, OccurrenceHandle)>) -> Option<(LayerLock, OccurrenceHandle)> {
        let members = self.layer_subtrees(roots);
        self.scene().order().iter().copied().filter(|h| members.contains(h)).find_map(|h| check(self, h))
    }
    pub fn is_locked(&self, id: OccurrenceHandle) -> bool {
        self.edit_lock_holder(id).is_some()
    }
    pub fn is_position_locked(&self, id: OccurrenceHandle) -> bool {
        self.position_lock_holder(id).is_some()
    }
    pub fn is_pixels_locked(&self, id: OccurrenceHandle) -> bool {
        self.pixels_lock_holder(id).is_some()
    }
    pub fn validate_content_write(&self, target: SourceTarget) -> Result<(), DrawingRefusal> {
        let owner = self.target_owner(target).ok_or(DrawingRefusal::NoLayer)?;
        match target {
            SourceTarget::Selection(_) => Err(DrawingRefusal::SelectionLayer),
            SourceTarget::Paint(_) if self.is_pixels_locked(owner) => Err(DrawingRefusal::Locked),
            SourceTarget::Coverage(_) if self.is_locked(owner) => Err(DrawingRefusal::Locked),
            _ => Ok(()),
        }
    }
    pub fn layer_is_visible(&self, id: OccurrenceHandle) -> bool {
        let scene = self.scene();
        let mut current = Some(id);
        while let Some(handle) = current {
            if !self.effective_visibility(handle) {
                return false;
            }
            current = scene.parent(handle);
        }
        true
    }
    pub fn reference_scope(&self)->SceneScope {self.scene().reference_scope()}
    pub fn references_below(&self, target: OccurrenceHandle) -> BTreeSet<OccurrenceHandle> {
        let scene = self.scene();
        let Some(index) = scene.position(target) else {
            return Default::default();
        };
        self.reference_members(|h| scene.position(h).is_some_and(|i| i > index))
    }
    pub fn composition_members(&self,roots:&[OccurrenceHandle])->BTreeSet<OccurrenceHandle> {self.scene().composition_members(roots)}
    fn reference_members(&self,keep:impl Fn(OccurrenceHandle)->bool)->BTreeSet<OccurrenceHandle> {
        let scene=self.scene();let roots:Vec<_>=scene.order().iter().copied().filter(|h|scene.occurrence(*h).is_some_and(|o|o.reference)).collect();
        let mut members=self.composition_members(&roots);members.retain(|h|keep(*h));
        for h in members.iter().copied().collect::<Vec<_>>() {let mut parent=scene.parent(h);while let Some(h)=parent{members.insert(h);parent=scene.parent(h);}}
        members
    }
    pub fn paint_leaves(&self, roots: &[OccurrenceHandle]) -> Result<Vec<OccurrenceHandle>, DrawingRefusal> {
        if roots.is_empty() {
            return Err(DrawingRefusal::NoLayer);
        }
        let scene = self.scene();
        for &h in roots {
            scene.occurrence(h).ok_or(DrawingRefusal::NoLayer)?;
        }
        let roots = self.layer_roots(&roots.iter().copied().collect());
        let mut members = BTreeSet::new();
        for &root in &roots {
            if scene.occurrence(root).is_some_and(|o| o.kind() == LayerKind::Effect)
                && !scene.effect(root).is_some_and(|e| e.program.kind == EffectKind::Generator)
            {
                return Err(DrawingRefusal::EffectWithoutBase);
            }
            let mut has_paint = false;
            for h in std::iter::once(root).chain(scene.descendants(root)) {
                let o = scene.occurrence(h).ok_or(DrawingRefusal::NoLayer)?;
                match o.kind() {
                    LayerKind::Paint => has_paint = true,
                    LayerKind::Group => {}
                    LayerKind::Object if matches!(o.content, OccurrenceContent::Vector(_)) => return Err(DrawingRefusal::Vector),
                    LayerKind::Object => return Err(DrawingRefusal::Object),
                    LayerKind::Selection => return Err(DrawingRefusal::SelectionLayer),
                    LayerKind::Effect if scene.effect(h).is_some_and(|e| e.program.kind == EffectKind::Generator) => return Err(DrawingRefusal::Fill),
                    LayerKind::Effect => continue,
                }
                if self.is_pixels_locked(h) {
                    return Err(DrawingRefusal::Locked);
                }
                members.insert(h);
            }
            if !has_paint {
                return Err(DrawingRefusal::Group);
            }
        }
        Ok(scene.order().iter().copied().filter(|h| members.contains(h) && scene.occurrence(*h).is_some_and(|o| o.kind() == LayerKind::Paint)).collect())
    }
    pub fn layer_move_targets(&self, roots: &[OccurrenceHandle]) -> Result<Vec<OccurrenceHandle>, DocumentError> {
        if roots.is_empty() {
            return Err(DocumentError::InvalidLayerOperation("Select artwork to transform"));
        }
        let scene = self.scene();
        for h in roots {
            scene.occurrence(*h).ok_or(DocumentError::MissingOccurrence(*h))?;
        }
        let roots = self.layer_roots(&roots.iter().copied().collect());
        let mut members = BTreeSet::new();
        for h in roots {
            let o = scene.occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?;
            if !o.positioned() {
                return Err(DocumentError::InvalidLayerOperation("Select paint layers, object layers or groups to move"));
            }
            let subtree = self.layer_subtrees(&[h]);
            if !subtree.iter().any(|h| scene.occurrence(*h).is_some_and(|o| matches!(o.kind(), LayerKind::Paint | LayerKind::Object))) {
                return Err(DocumentError::InvalidLayerOperation("This group has no paint or object layers"));
            }
            members.extend(subtree);
        }
        for h in &members {
            let o = scene.occurrence(*h).unwrap();
            if self.is_position_locked(*h) {
                return Err(DocumentError::ProtectedOccurrence(*h));
            }
            if scene.source_target(*h).and_then(|t| self.target_operations(t)).is_some_and(|ops| !ops.is_empty())
                || o.mask.as_ref().and_then(|m| self.target_operations(SourceTarget::Coverage(m.source))).is_some_and(|ops| !ops.is_empty())
            {
                return Err(DocumentError::InvalidLayerOperation("Wait for the current edit"));
            }
        }
        Ok(scene.order().iter().copied().filter(|h| members.contains(h)).collect())
    }
    pub fn move_layers_edit(&self, moves: &[(OccurrenceHandle, [i64; 2])]) -> Result<Edit, DocumentError> {
        let roots: Vec<_> = moves.iter().map(|&(h, _)| h).collect();
        self.layer_move_targets(&roots)?;
        let deltas: std::collections::BTreeMap<OccurrenceHandle, [i64; 2]> = moves.iter().copied().collect();
        let mut edits = Vec::new();
        for h in self.layer_roots(&roots.iter().copied().collect()) {
            let delta = deltas[&h];
            if delta == [0; 2] { continue; }
            let mut o = self.scene().occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?.clone();
            o.offset = crate::offsets::checked_add(o.offset, delta).ok_or(DocumentError::InvalidLayerOperation("A layer offset exceeds the editor's range"))?;
            edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, h, Some(o))?));
        }
        Ok(Edit::Batch(edits))
    }
    pub fn move_target_edit(&self, delta: [i64; 2]) -> Result<Edit, DocumentError> {
        let h = self.working.occurrence.ok_or(DocumentError::InvalidLayerOperation("Select artwork to move"))?;
        let mut o = self.scene().occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?.clone();
        let mask_target = matches!(self.working.target, Some(SourceTarget::Coverage(_)));
        let invalid = || DocumentError::InvalidLayerOperation("A layer offset exceeds the editor's range");
        let positioned = o.positioned();
        let mask_only = mask_target && o.mask.as_ref().is_some_and(|mask| !mask.linked || !positioned);
        let locked = if mask_only { self.is_locked(h) } else { self.is_position_locked(h) };
        if locked {
            return Err(DocumentError::ProtectedOccurrence(h));
        }
        match o.mask.as_mut() {
            Some(mask) if mask_only => mask.offset = crate::offsets::checked_add(mask.offset, delta).ok_or_else(invalid)?,
            _ if positioned => o.offset = crate::offsets::checked_add(o.offset, delta).ok_or_else(invalid)?,
            _ => return Err(DocumentError::InvalidLayerOperation("Select artwork to move")),
        }
        Ok(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, h, Some(o))?))
    }
    pub fn translate_target_edit(&self, target: SourceTarget, delta: [i64; 2]) -> Result<Edit, DocumentError> {
        let h = self.target_owner(target).ok_or(DocumentError::MissingTarget(target))?;
        let mut o = self.scene().occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?.clone();
        let invalid = || DocumentError::InvalidLayerOperation("A layer offset exceeds the editor's range");
        let paint = matches!(o.content, OccurrenceContent::Paint(_));
        let mask_only = matches!(target, SourceTarget::Coverage(_)) && o.mask.as_ref().is_some_and(|mask| !(paint && mask.linked));
        let locked = if mask_only { self.is_locked(h) } else { self.is_position_locked(h) };
        if locked {
            return Err(DocumentError::ProtectedOccurrence(h));
        }
        match (target, o.mask.as_mut()) {
            (SourceTarget::Coverage(_), Some(mask)) if mask_only => mask.offset = crate::offsets::checked_add(mask.offset, delta).ok_or_else(invalid)?,
            (SourceTarget::Coverage(_) | SourceTarget::Paint(_), _) if paint => o.offset = crate::offsets::checked_add(o.offset, delta).ok_or_else(invalid)?,
            _ => return Err(DocumentError::MissingTarget(target)),
        }
        Ok(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, h, Some(o))?))
    }
    pub(crate) fn shifted_occurrence_edits(&self, h: OccurrenceHandle, shift: [i64; 2]) -> Result<Vec<Edit>, DocumentError> {
        let scene = self.scene();
        let occurrence = scene.occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?;
        let mut edits = Vec::new();
        if shift == [0; 2] {
            return Ok(edits);
        }
        if let OccurrenceContent::Selection(selection) = occurrence.content {
            let mut saved = self.artwork.selections.get(selection).ok_or(DocumentError::MissingTarget(SourceTarget::Selection(selection)))?.clone();
            saved.selection = saved.selection.translated(crate::offsets::point(shift));
            edits.push(Edit::SavedSelection(RecordChange::replace(&self.artwork.selections, selection, Some(saved))?));
        }
        edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, h, Some(occurrence.shifted(shift)?))?));
        Ok(edits)
    }
}

impl Document {
    pub fn select_occurrence_edit(&self, id: OccurrenceHandle) -> Result<Edit, DocumentError> {
        self.scene().occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        let mut working = self.working.clone();
        if let Some(previous) = working.occurrence.filter(|h| {
            self.scene().occurrence(*h).is_some_and(|o| matches!(o.content, OccurrenceContent::Selection(_)))
        }) {
            working.selection_overlays.visibility.insert(previous, false);
        }
        if matches!(self.scene().occurrence(id).unwrap().content, OccurrenceContent::Selection(_)) {
            working.selection_overlays.visibility.insert(id, true);
        }
        working.occurrence = Some(id);
        working.layer_selection = BTreeSet::from([id]);
        working.layer_anchor = Some(id);
        working.target = self.scene().source_target(id);
        working.inspect_mask = None;
        Ok(Edit::Working(working))
    }
    pub fn move_occurrence_edit(&self, id: OccurrenceHandle, to: usize) -> Result<Edit, DocumentError> {
        self.reparent_occurrence_edit(id, self.scene().parent(id), to)
    }

    pub fn can_delete_layers(&self, selected: &[OccurrenceHandle]) -> bool {
        self.deletion_ids(selected).is_ok()
    }
    fn deletion_ids(&self, selected: &[OccurrenceHandle]) -> Result<(BTreeSet<OccurrenceHandle>, BTreeSet<OccurrenceHandle>), DocumentError> {
        if selected.is_empty() { return Err(DocumentError::InvalidLayerOperation("Select layers first")); }
        let scene = self.scene();
        let ids: BTreeSet<_> = selected.iter().copied().collect();
        for &id in &ids {
            scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
            if self.is_locked(id) { return Err(DocumentError::ProtectedOccurrence(id)); }
        }
        let promote: BTreeSet<_> = ids.iter().copied().filter(|id|
            scene.occurrence(*id).is_some_and(|o| o.kind() == LayerKind::Group)
                && scene.descendants(*id).iter().any(|h| !ids.contains(h))).collect();
        for &id in &promote { self.validate_ungroup(id, &ids, &promote)?; }
        for &target in &ids {
            if let Some(id) = scene.attached(target).find(|id| !ids.contains(id) && self.is_locked(*id)) { return Err(DocumentError::ProtectedOccurrence(id)); }
        }
        Ok((ids, promote))
    }
    pub fn delete_layers_edit(&self, selected: &[OccurrenceHandle]) -> Result<Edit, DocumentError> {
        let (ids, promote) = self.deletion_ids(selected)?;
        let scene = self.scene();
        let removed: BTreeSet<_> = ids.difference(&promote).copied().collect();
        let mut edits = Vec::new();
        for &id in scene.order() {
            if !removed.contains(&id) && scene.attachment_target(id).is_some_and(|target| ids.contains(&target)) {
                if self.is_locked(id) { return Err(DocumentError::ProtectedOccurrence(id)); }
                let mut occurrence = scene.occurrence(id).unwrap().clone();
                occurrence.attachment = crate::Attachment::None;
                edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, id, Some(occurrence))?));
            }
        }
        for (h, _, original) in self.artwork.stacks.iter() {
            let mut stack = original.clone();
            stack.entries.retain(|h| !removed.contains(h));
            if *original != stack { edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks, h, Some(stack))?)); }
        }
        edits.extend(self.removal_edits(&removed)?);
        let mut candidate = self.clone();
        candidate.apply(Edit::Batch(edits.clone()))?;
        for &id in scene.order().iter().rev().filter(|id| promote.contains(id)) {
            let edit = candidate.ungroup_layer_edit(id)?;
            candidate.apply(edit.clone())?;
            edits.push(edit);
        }
        let mut working = self.working.clone();
        if working.occurrence.is_some_and(|id| ids.contains(&id)) {
            let at = scene.position(working.occurrence.unwrap()).unwrap();
            working.occurrence = scene.order()[at..].iter().chain(scene.order()[..at].iter().rev()).copied().find(|h| !ids.contains(h));
            working.target = working.occurrence.and_then(|h| scene.source_target(h));
            working.inspect_mask = None;
            working.layer_selection = working.occurrence.into_iter().collect();
            working.layer_anchor = working.occurrence;
        } else { working.layer_selection.retain(|id| !ids.contains(id)); }
        edits.push(Edit::Working(working));
        Ok(Edit::Batch(edits))
    }
    pub fn group_layers_edit(
        &self,
        roots: &[OccurrenceHandle],
        blend: LayerBlend,
        name: impl Into<Arc<str>>,
    ) -> Result<Edit, DocumentError> {
        let scene = self.scene();
        let roots=self.relationship_roots(roots);
        let first = *roots.first().ok_or(DocumentError::InvalidLayerOperation("Select layers first"))?;
        let parent = scene.parent(first);
        let stack = scene.stack(first).ok_or(DocumentError::MissingOccurrence(first))?;
        let selected: BTreeSet<_> = roots.iter().copied().collect();
        for h in &roots {
            scene.occurrence(*h).ok_or(DocumentError::MissingOccurrence(*h))?;
            if self.is_position_locked(*h) {
                return Err(DocumentError::ProtectedOccurrence(*h));
            }
            if scene.parent(*h) != parent {
                return Err(DocumentError::InvalidLayerOperation("Select layers in the same group"));
            }
        }
        for h in self.layer_subtrees(&roots) {
            if self.is_locked(h) { return Err(DocumentError::ProtectedOccurrence(h)); }
        }
        let siblings = scene.children(parent);
        let positions: Vec<_> = siblings.iter().enumerate().filter(|(_, h)| selected.contains(h)).map(|(i, _)| i).collect();
        if positions.len() != roots.len() {
            return Err(DocumentError::InvalidLayerOperation("Select neighboring layers to group"));
        }
        for h in siblings {
            if scene.occurrence(*h).is_some_and(|o| o.attachment.is_clip())
                && self.clipping_base(*h).is_none_or(|b| selected.contains(h) != selected.contains(&b))
            {
                return Err(DocumentError::InvalidLayerOperation("Include the complete clipping stack"));
            }
        }
        let nested = RecordChange::insert(
            &self.artwork.stacks,
            Stack { entries: siblings.iter().copied().filter(|h| selected.contains(h)).collect() },
        );
        let mut group = Occurrence::new(OccurrenceContent::Stack(nested.handle), name);
        let blend = if roots.iter().any(|h| scene.occurrence(*h).is_some_and(|o| o.blend != LayerBlend::Normal)
            || scene.effect(*h).is_some_and(|effect| effect.program.kind == EffectKind::Adjustment && scene.effect_owner(*h).is_none())) {
            LayerBlend::PassThrough
        } else { blend };
        group.blend = blend;
        let occurrence = RecordChange::insert(&self.artwork.occurrences, group);
        let mut containing = self.artwork.stacks.get(stack).unwrap().clone();
        containing.entries.retain(|h| !selected.contains(h));
        containing.entries.insert(positions[0], occurrence.handle);
        self.checked_relationship_edit(Edit::Batch(vec![
            Edit::Stack(nested),
            Edit::Occurrence(occurrence),
            Edit::Stack(RecordChange::replace(&self.artwork.stacks, stack, Some(containing))?),
        ]),&roots)
    }
    fn validate_ungroup(&self, id: OccurrenceHandle, deleted: &BTreeSet<OccurrenceHandle>, promoted: &BTreeSet<OccurrenceHandle>) -> Result<(), DocumentError> {
        let scene = self.scene();
        let group = scene.occurrence(id).ok_or(DocumentError::MissingOccurrence(id))?;
        if self.is_locked(id) { return Err(DocumentError::ProtectedOccurrence(id)); }
        for h in self.layer_subtrees(&[id]) {
            if !deleted.contains(&h) && self.is_locked(h) { return Err(DocumentError::ProtectedOccurrence(h)); }
        }
        if group.kind() != LayerKind::Group || group.opacity != 1. || group.mask.is_some()
            || !(group.passes_through() || group.blend == LayerBlend::Normal)
            || group.attachment != crate::Attachment::None && !scene.attachment_target(id).is_some_and(|h| deleted.contains(&h))
            || scene.attached_effects(id).iter().any(|h| !deleted.contains(h))
            || scene.clipped(id).iter().any(|h| !deleted.contains(h)) {
            return Err(DocumentError::InvalidLayerOperation("Remove the group mask, blend and opacity effects before ungrouping"));
        }
        let mut children = scene.children(Some(id)).to_vec();
        while let Some(h) = children.pop() {
            if promoted.contains(&h) { children.extend(scene.children(Some(h))); continue; }
            if deleted.contains(&h) { continue; }
            let child = scene.occurrence(h).unwrap();
            if self.is_locked(h) { return Err(DocumentError::ProtectedOccurrence(h)); }
            if !group.passes_through() && (child.blend != LayerBlend::Normal
                || scene.effect(h).is_some_and(|effect| effect.program.kind == EffectKind::Adjustment && scene.effect_owner(h).is_none_or(|owner| deleted.contains(&owner)))) {
                return Err(DocumentError::InvalidLayerOperation("Remove the group mask, blend and opacity effects before ungrouping"));
            }
        }
        Ok(())
    }
    pub fn ungroup_layer_edit(&self, id: OccurrenceHandle) -> Result<Edit, DocumentError> {
        self.validate_ungroup(id, &BTreeSet::new(), &BTreeSet::new())?;
        let scene = self.scene();
        let group = scene.occurrence(id).unwrap();
        let children = scene.children(Some(id));
        let mut edits = Vec::new();
        for h in children {
            let mut child_edits = self.shifted_occurrence_edits(*h, group.offset)?;
            let mut child = match child_edits.pop() { Some(Edit::Occurrence(change)) => change.value.unwrap(), _ => scene.occurrence(*h).unwrap().clone() };
            child.visible &= group.visible;
            child.reference |= group.reference;
            edits.extend(child_edits);
            edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, *h, Some(child))?));
        }
        let stack = scene.stack(id).unwrap();
        let mut containing = self.artwork.stacks.get(stack).unwrap().clone();
        let index = containing.entries.iter().position(|h| *h == id).unwrap();
        containing.entries.splice(index..index + 1, children.iter().copied());
        let OccurrenceContent::Stack(nested) = group.content else { unreachable!() };
        edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks, nested, Some(Stack::default()))?));
        edits.push(Edit::Stack(RecordChange::replace(&self.artwork.stacks, stack, Some(containing))?));
        edits.push(Edit::Occurrence(RecordChange::replace(&self.artwork.occurrences, id, None)?));
        for (note_handle, _, note) in self.artwork.import_notes.iter() {
            if note.occurrence == id {
                edits.push(Edit::ImportNote(RecordChange::remove(&self.artwork.import_notes, note_handle)?));
            }
        }
        let mut working = self.working.clone();
        if working.layer_selection.remove(&id) { working.layer_selection.extend(children); }
        if working.occurrence == Some(id) {
            working.occurrence = children.first().copied().or_else(|| {
                let siblings = scene.children(scene.parent(id));
                let at = siblings.iter().position(|h| *h == id).unwrap();
                siblings.get(at + 1).copied().or_else(|| at.checked_sub(1).map(|at| siblings[at]))
                    .or_else(|| scene.parent(id))
            });
            if working.layer_selection.is_empty() { working.layer_selection.extend(working.occurrence); }
            working.layer_anchor = working.occurrence;
            working.target = working.occurrence.and_then(|h| scene.source_target(h));
            working.inspect_mask = None;
        }
        if working != self.working { edits.push(Edit::Working(working)); }
        Ok(Edit::Batch(edits))
    }
}

impl Document {
    pub fn effect_edits(&self, changes: Vec<RecordChange<EffectApplication>>) -> Result<Vec<Edit>, DocumentError> {
        if changes.is_empty() { return Ok(Vec::new()); }
        let mut effects = self.artwork.effects.clone();
        for change in &changes {
            effects.change(change.handle, change.id, change.value.clone()).map_err(DocumentError::InvalidLayerOperation)?;
        }
        let removed_effects: BTreeSet<_> = self.artwork.effects.iter().map(|(handle, _, _)| handle)
            .filter(|handle| effects.get(*handle).is_none()).collect();
        let mut edits: Vec<_> = changes.into_iter().map(Edit::Effect).collect();
        for (handle, _, output) in self.artwork.outputs.iter() {
            if output.context.phases.iter().any(|(effect, _)| removed_effects.contains(effect)) {
                let mut changed = output.clone();
                Arc::make_mut(&mut changed.context.phases).retain(|(effect, _)| !removed_effects.contains(effect));
                edits.push(Edit::Output(RecordChange::replace(&self.artwork.outputs, handle, Some(changed))?));
            }
        }
        Ok(edits)
    }

    pub(crate) fn removal_edits(&self, ids: &BTreeSet<OccurrenceHandle>) -> Result<Vec<Edit>, DocumentError> {
        let mut paints = BTreeSet::new();
        let mut objects=BTreeSet::new();let mut vectors=BTreeSet::new();
        let mut coverage = BTreeSet::new();
        let mut stacks = BTreeSet::new();
        let mut effects = BTreeSet::new();
        let mut selections = BTreeSet::new();
        for h in ids {
            let o = self.artwork.occurrences.get(*h).ok_or(DocumentError::MissingOccurrence(*h))?;
            match o.content {
                OccurrenceContent::Paint(h) => {
                    paints.insert(h);
                }
                OccurrenceContent::Objects(h)=>{objects.insert(h);},
                OccurrenceContent::Vector(h)=>{vectors.insert(h);},
                OccurrenceContent::Stack(h) => {
                    stacks.insert(h);
                }
                OccurrenceContent::Effect(h) => {
                    effects.insert(h);
                }
                OccurrenceContent::Selection(h) => {
                    selections.insert(h);
                }
            }
            if let Some(mask) = &o.mask {
                coverage.insert(mask.source);
            }
        }
        for (h, _, o) in self.artwork.occurrences.iter().filter(|(h, _, _)| !ids.contains(h)) {
            let _ = h;
            match o.content {
                OccurrenceContent::Paint(h) => {
                    paints.remove(&h);
                }
                OccurrenceContent::Objects(h)=>{objects.remove(&h);},
                OccurrenceContent::Vector(h)=>{vectors.remove(&h);},
                OccurrenceContent::Stack(h) => {
                    stacks.remove(&h);
                }
                OccurrenceContent::Effect(h) => {
                    effects.remove(&h);
                }
                OccurrenceContent::Selection(h) => {
                    selections.remove(&h);
                }
            }
            if let Some(mask) = &o.mask {
                coverage.remove(&mask.source);
            }
        }
        let mut edits = Vec::new();
        for h in ids {
            edits.push(Edit::Occurrence(RecordChange::remove(&self.artwork.occurrences, *h)?));
        }
        for h in paints {
            edits.push(Edit::Paint(RecordChange::remove(&self.artwork.paint, h)?));
        }
        for h in objects {edits.push(Edit::ImageObject(RecordChange::remove(&self.artwork.objects,h)?));}
        for h in vectors {edits.push(Edit::Vector(RecordChange::remove(&self.artwork.vectors,h)?));}
        for h in coverage {
            edits.push(Edit::Coverage(RecordChange::remove(&self.artwork.coverage, h)?));
        }
        for h in stacks {
            edits.push(Edit::Stack(RecordChange::remove(&self.artwork.stacks, h)?));
        }
        edits.extend(self.effect_edits(effects.into_iter().map(|h| RecordChange::remove(&self.artwork.effects, h)).collect::<Result<_, _>>()?)?);
        for h in selections {
            edits.push(Edit::SavedSelection(RecordChange::remove(&self.artwork.selections, h)?));
        }
        for (note_handle, _, note) in self.artwork.import_notes.iter() {
            if ids.contains(&note.occurrence) {
                edits.push(Edit::ImportNote(RecordChange::remove(&self.artwork.import_notes, note_handle)?));
            }
        }
        Ok(edits)
    }
}

#[cfg(test)]
mod organization_tests {
    use super::*;
    use crate::operation_test_support as fixture;
    use fixture::*;
    #[test]
    fn paint_operations_accept_extended_rgb_and_reject_invalid_coverage() {
        let operations = |color| {
            [
                RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color, alpha_locked: false },
                RasterOperationKind::Gradient { texture: Default::default(),
                    start: Point { x: 10., y: 20. },
                    end: Point { x: 80., y: 60. },
                    gradient: crate::GradientDefinition::new([0.,1.].map(|position|crate::GradientStop {position,color:crate::color::RgbColor {space:crate::color::RgbSpace::Srgb,linear_rgb:Some([color[0],color[1],color[2]]),rgba:std::array::from_fn(|c|if c==3 {color[c]}else{crate::color::RgbSpace::Srgb.encode(f64::from(color[c])) as f32})}}).to_vec()),
                    shape:crate::GradientShape::Linear, reverse:false, opacity:1.,
                    alpha_locked: false,
                },
                RasterOperationKind::Figure(crate::Figure {
                    shape: crate::FigureShape::Rectangle,
                    paint: crate::FigurePaint::Both,
                    start: Point { x: 10., y: 20. },
                    end: Point { x: 80., y: 60. },
                    width: 4.,
                    colors: [color; 2],
                    alpha_locked: false,
                    erase: false,
                    symmetry: None,
                }),
            ]
            .map(|kind| RasterOperation {
                placement: Affine::IDENTITY,
                coverage: CoverageSnapshot::reveal_all(CoverageHandle::from_index(20), [100; 2], [0; 2]),
                kind,
            })
        };
        // Portable P3 red is outside sRGB even in an ordinary SDR document.
        let p3 = color::RgbColor::new(color::RgbSpace::DisplayP3, [1., 0., 0., 0.8]).unwrap().linear_in(color::RgbSpace::Srgb).unwrap();
        assert!(p3[0] > 1. && p3[1] < 0.);
        for color in [p3, [8., -0.125, 2., 0.25], [-0.01, 1.01, 0., 0.], [1.; 4]] {
            for operation in operations(color) {
                operation.validate([100; 2]).unwrap();
            }
        }
        for channel in 0..4 {
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let mut color = [0.5; 4];
                color[channel] = value;
                for operation in operations(color) {
                    assert!(operation.validate([100; 2]).is_err(), "channel {channel}: {value}");
                }
            }
        }
        for strength in [f32::NAN, f32::INFINITY, -0.001, 2.001] {
            for mut operation in operations([0.5; 4]).into_iter().take(2) {
                match &mut operation.kind {
                    RasterOperationKind::Fill { texture, .. } | RasterOperationKind::Gradient { texture, .. } => texture.strength = strength,
                    _ => unreachable!(),
                }
                assert!(operation.validate([100; 2]).is_err());
            }
        }
        for alpha in [-0.001, 1.001] {
            for operation in operations([0.5, 0.5, 0.5, alpha]) {
                assert!(operation.validate([100; 2]).is_err());
            }
        }
    }

    #[test]
    fn blend_codes_are_stable_and_every_mode_has_one_menu_place() {
        let shipped = ["Normal", "Multiply", "Screen", "Add", "Overlay", "SoftLight", "Color", "Darken", "Lighten",
            "ColorBurn", "LinearBurn", "ColorDodge", "HardLight", "VividLight", "LinearLight", "PinLight", "HardMix",
            "Difference", "Exclusion", "Subtract", "Divide", "Hue", "Saturation", "Luminosity", "PassThrough", "AddGlow",
            "GlowDodge", "DarkerColor", "LighterColor"];
        assert_eq!(shipped.len(), LayerBlend::ALL.len());
        for (code, name) in shipped.into_iter().enumerate() {
            let blend = LayerBlend::from_code(code as u32).unwrap();
            assert_eq!(serde_json::to_value(blend).unwrap(), name);
            assert_eq!(serde_json::from_value::<LayerBlend>(name.into()).unwrap(), blend);
        }
        for (code, blend) in LayerBlend::ALL.into_iter().enumerate() {
            assert_eq!(blend.code(), code as u32);
            assert_eq!(LayerBlend::from_code(blend.code()), Some(blend));
        }
        assert_eq!(LayerBlend::from_code(LayerBlend::ALL.len() as u32), None);
        let menu: Vec<_> = LayerBlend::MENU.into_iter().flatten().copied().collect();
        assert_eq!(menu.len(), LayerBlend::ALL.len());
        assert!(LayerBlend::ALL.iter().all(|b| menu.contains(b)));
        assert_eq!(LayerBlend::MENU[0], [LayerBlend::PassThrough, LayerBlend::Normal]);
        let float: Vec<_> = menu.iter().filter(|b| b.offered(LayerKind::Paint, true)).map(|b| b.label()).collect();
        assert!(!float.contains(&"Overlay") && !float.contains(&"Hard Mix") && float.contains(&"Linear Light"));
        assert!(menu.iter().all(|b| b.offered(LayerKind::Group, false)));
        let paint: Vec<_> = menu.iter().filter(|b| b.offered(LayerKind::Paint, false)).collect();
        assert_eq!(paint.len(), menu.len() - 1);
        assert!(!paint.contains(&&LayerBlend::PassThrough));
        assert!(LayerBlend::PassThrough.offered(LayerKind::Group, true));
    }

    #[test]
    fn placement_composes_group_offsets_and_linked_masks() {
        let mut doc = document([2000, 1500], &["Group", "Ink"]);
        nest(&mut doc, "Group", &["Ink"]);
        occurrence_mut(&mut doc, "Group").offset = [20, -30];
        occurrence_mut(&mut doc, "Ink").offset = [6, 9];
        let ink = id(&doc, "Ink");
        let mask = add_mask(&mut doc, ink, [2000, 1500], [10, 9]);
        let target = target(&doc, "Ink");
        let mask_target = SourceTarget::Coverage(mask);
        let p = Point { x: 100., y: 200. };
        assert_eq!(doc.local_to_document(target).map(p), Point { x: 126., y: 179. });
        assert_eq!(doc.local_to_document(mask_target).map(p), Point { x: 136., y: 188. });
        occurrence_mut(&mut doc, "Ink").mask.as_mut().unwrap().linked = false;
        assert_eq!(doc.local_to_document(mask_target).map(p), Point { x: 130., y: 179. });
        let mut invalid = occurrence(&doc, "Ink").clone();
        invalid.offset = [offsets::MAX_OFFSET + 1, 0];
        assert!(doc.apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, ink, Some(invalid)).unwrap())).is_err());
    }
    #[test]
    fn offsets_compose_as_integers_and_refuse_overflow_instead_of_clamping() {
        let mut doc = document([64, 64], &["Group", "Ink"]);
        nest(&mut doc, "Group", &["Ink"]);
        occurrence_mut(&mut doc, "Group").offset = [offsets::MAX_OFFSET, -offsets::MAX_OFFSET];
        occurrence_mut(&mut doc, "Ink").offset = [3 - offsets::MAX_OFFSET, offsets::MAX_OFFSET - 2];
        let ink = id(&doc, "Ink");
        assert_eq!(doc.target_offset(target(&doc, "Ink")), [3, -2]);
        assert_eq!(doc.layer_offset(ink), [3, -2]);
        let mut far = occurrence(&doc, "Ink").clone();
        far.offset = [i64::MAX, 0];
        assert!(far.shifted([1, 0]).is_err());
        assert_eq!(far.shifted([-1, 4]).unwrap().offset, [i64::MAX - 1, 4]);
        let mask = MaskUse { source: CoverageHandle::INVALID, enabled: true, linked: false, inverted: false, offset: [i64::MIN, 0] };
        let mut linked = mask.clone();
        assert!(linked.set_linked(true, &Occurrence { offset: [1, 0], ..far.clone() }).is_err());
        assert_eq!(linked, mask);
    }
    #[test]
    fn saved_selection_navigation_overrides_only_overlays_and_respects_hidden_groups() {
        let mut doc = document([64; 2], &["Group", "One", "Two", "Paint"]);
        saved(&mut doc, "One", Selection::full());
        saved(&mut doc, "Two", Selection::full());
        nest(&mut doc, "Group", &["One", "Two"]);
        occurrence_mut(&mut doc, "Group").visible = false;
        let one = id(&doc, "One");
        doc.working.selection_overlays.visibility.insert(one, false);
        let two = id(&doc, "Two");
        let paint = id(&doc, "Paint");
        let authored = doc.artwork.clone();
        let edit = doc.select_occurrence_edit(one).unwrap();
        assert!(matches!(edit, Edit::Working(_)));
        doc.apply(edit).unwrap();
        assert!(doc.effective_visibility(one));
        assert!(!doc.layer_is_visible(one), "a hidden parent still hides the selected overlay");
        assert_eq!(doc.artwork, authored);

        occurrence_mut(&mut doc, "Group").visible = true;
        let authored = doc.artwork.clone();
        assert!(doc.layer_is_visible(one));
        assert!(layer_is_visible(doc.scene(), one));
        doc.apply(doc.select_occurrence_edit(two).unwrap()).unwrap();
        assert!(!doc.layer_is_visible(one));
        assert!(layer_is_visible(doc.scene(), one), "authored scene visibility ignores working overlays");
        assert!(doc.layer_is_visible(two));
        assert_eq!(doc.working.selection_overlays.visibility.get(&one), Some(&false));
        assert_eq!(doc.working.selection_overlays.visibility.get(&two), Some(&true));
        doc.apply(doc.select_occurrence_edit(two).unwrap()).unwrap();
        assert!(doc.layer_is_visible(two), "reselecting keeps the selected overlay shown");
        doc.apply(doc.select_occurrence_edit(paint).unwrap()).unwrap();
        assert!(!doc.layer_is_visible(two));
        assert!(doc.layer_is_visible(paint));
        assert!(!doc.working.selection_overlays.visibility.contains_key(&paint));
        assert_eq!(doc.artwork, authored);
    }

    #[test]
    fn pending_mask_operations_validate_before_submission() {
        let op = RasterOperation {
            placement: Affine::IDENTITY,
            coverage: CoverageSnapshot::reveal_all(CoverageHandle::from_index(20), [100; 2], [0; 2]),
            kind: RasterOperationKind::Transform(ImageTransform::default()),
        };
        let mut mask = CoverageSnapshot::reveal_all(CoverageHandle::from_index(9), [100; 2], [0; 2]);
        #[cfg_attr(target_arch="wasm32",expect(clippy::arc_with_non_send_sync,reason="Shared single-threaded Wasm ownership preserves the native Arc contract"))]
        let operations = Arc::new(vec![op.clone()]);
        mask.source.operations = operations;
        assert!(mask.validate().is_ok());
        let mut snapshot = RasterOperation { placement: Affine::IDENTITY, coverage: mask.clone(), kind: RasterOperationKind::ApplyMask };
        assert!(snapshot.validate([100; 2]).is_ok());
        for mut operation in [op.clone(), snapshot.clone()] {
            operation.placement = Affine::translation(Point { x: 12., y: -7. });
            assert!(operation.validate([100; 2]).is_err());
        }
        snapshot.kind = op.kind;
        assert!(snapshot.validate([100; 2]).is_err());
        mask.source.operations = Arc::default();
        mask.source.default_coverage = f32::NAN;
        assert!(mask.validate().is_err());
        mask.source.default_coverage = 1.;
        mask.use_.offset = [0, i64::MIN];
        assert!(mask.validate().is_err());
    }
    fn reference_names(doc: &Document) -> Vec<String> {
        let scope = doc.reference_scope();
        doc.scene()
            .order()
            .iter()
            .copied()
            .filter(|h| doc.scene().with_scope(&scope).visible(*h))
            .map(|h| doc.scene().occurrence(h).unwrap().name.to_string())
            .collect()
    }
    #[test]
    fn references_preserve_objects_and_ancestors_not_unrelated_siblings() {
        let mut doc = document([128; 2], &["Group", "Clip", "Line", "Unrelated", "Ink"]);
        let group = nest(&mut doc, "Group", &["Clip", "Line", "Unrelated"]);
        occurrence_mut(&mut doc, "Group").offset = [5, 8];
        occurrence_mut(&mut doc, "Clip").attachment = crate::Attachment::Clip;
        crate::operation_test_support::refresh(&mut doc);
        assert!(reference_names(&doc).is_empty());
        for name in ["Line", "Clip"] {
            occurrence_mut(&mut doc, name).reference = true;
            assert_eq!(reference_names(&doc), ["Group", "Clip", "Line"]);
            let snapshot = doc.snapshot();
            assert_eq!(snapshot.view().occurrence(group), doc.scene().occurrence(group));
            assert_eq!(snapshot.view().order(), doc.scene().order());
            occurrence_mut(&mut doc, name).reference = false;
        }
        occurrence_mut(&mut doc, "Group").reference = true;
        assert_eq!(reference_names(&doc), ["Group", "Clip", "Line", "Unrelated"]);
        occurrence_mut(&mut doc, "Group").visible = false;
        assert!(reference_names(&doc).is_empty());
    }
    #[test]
    fn reference_leaves_inherit_marks_and_exclude_hidden_ancestors_paper_and_effects() {
        let mut doc = document([128; 2], &["Outer", "Inner", "Paint", "Object", "Hidden", "Effect", "Unmarked"]);
        nest(&mut doc, "Inner", &["Paint", "Object", "Hidden", "Effect"]);
        nest(&mut doc, "Outer", &["Inner"]);
        effect(&mut doc, "Effect", "solid_color");
        let object = doc.artwork.objects.insert(PortableId::random(), ImageObject::new(
            color::source::rgba8_source([2; 2], |_, _| [255; 4]).into())).unwrap();
        occurrence_mut(&mut doc, "Object").content = OccurrenceContent::Objects(object);
        occurrence_mut(&mut doc, "Outer").reference = true;
        occurrence_mut(&mut doc, "Hidden").visible = false;
        let paper = doc.bottom_paper().unwrap();
        doc.artwork.occurrences.get_mut(paper).unwrap().reference = true;
        refresh(&mut doc);
        let leaves = |doc: &Document| doc.scene().reference_leaves().into_iter()
            .map(|h| doc.scene().occurrence(h).unwrap().name.to_string()).collect::<Vec<_>>();
        assert_eq!(leaves(&doc), ["Paint", "Object"]);
        let snapshot = doc.snapshot();
        occurrence_mut(&mut doc, "Inner").visible = false;
        assert!(leaves(&doc).is_empty());
        assert_eq!(snapshot.view().reference_leaves().len(), 2);
        occurrence_mut(&mut doc, "Inner").visible = true;
        occurrence_mut(&mut doc, "Outer").reference = false;
        occurrence_mut(&mut doc, "Object").reference = true;
        assert_eq!(leaves(&doc), ["Object"]);
        occurrence_mut(&mut doc, "Outer").visible = false;
        assert!(leaves(&doc).is_empty());
    }
    #[test]
    fn clipping_stack_top_respects_siblings_and_hidden_members() {
        let mut doc = document([100; 2], &["Group", "Hidden clip", "Second", "Base", "Other root"]);
        nest(&mut doc, "Group", &["Hidden clip", "Second", "Base"]);
        for name in ["Hidden clip", "Second"] {
            occurrence_mut(&mut doc, name).attachment = crate::Attachment::Clip;
            occurrence_mut(&mut doc, name).visible = false;
        }
        assert_eq!(doc.clipping_stack_top(id(&doc, "Base")), Some(id(&doc, "Hidden clip")));
        assert_eq!(doc.clipping_stack_top(id(&doc, "Second")), Some(id(&doc, "Hidden clip")));
        assert_eq!(doc.clipping_stack_top(id(&doc, "Other root")), Some(id(&doc, "Other root")));
        assert_eq!(doc.clipping_stack_top(OccurrenceHandle::INVALID), None);
    }
    #[test]
    fn grouping_and_ungrouping_preserve_order_and_world_coordinates() {
        let mut doc = document([100; 2], &["Texture", "Ink"]);
        let texture = id(&doc, "Texture");
        let ink = id(&doc, "Ink");
        let mask = add_mask(&mut doc, texture, [100; 2], [7, 9]);
        let roots = doc.layer_roots(&[ink, texture].into());
        let name = "  Group { $name }「グループ」🖌️\u{2068}literal\u{2069}  ";
        doc.apply(doc.group_layers_edit(&roots, LayerBlend::Normal, name).unwrap()).unwrap();
        let group = id(&doc, name);
        assert_eq!(occurrence(&doc, name).name.as_ref(), name);
        assert_eq!(doc.layer_roots(&[group, texture].into()), vec![group]);
        occurrence_mut(&mut doc, name).offset = [20, -10];
        occurrence_mut(&mut doc, name).reference = true;
        insert_paint(&mut doc, "Outside", 0, None);
        doc.apply(doc.move_occurrence_edit(texture, 0).unwrap()).unwrap();
        let offset = doc.layer_offset(texture);
        let mask_offset = doc.target_offset(SourceTarget::Coverage(mask));
        let before = doc.clone();
        let order: Vec<_> = doc.scene().order().iter().copied().filter(|h| *h != group).collect();
        let undo = doc.apply(doc.ungroup_layer_edit(group).unwrap()).unwrap();
        assert_eq!(doc.scene().order(), order);
        assert_eq!(doc.layer_offset(texture), offset);
        assert_eq!(doc.target_offset(SourceTarget::Coverage(mask)), mask_offset);
        assert_eq!(doc.scene().references(), [ink, texture].into());
        doc.apply(undo).unwrap();
        restored(&before, &doc);
        assert_eq!(doc.scene().references(), before.scene().references());
        occurrence_mut(&mut doc, name).opacity = 0.5;
        assert!(doc.ungroup_layer_edit(group).is_err());
    }
    #[test]
    fn bulk_edits_protect_clipping_stacks_and_locks() {
        let mut doc = document([100; 2], &["Shade", "Ink"]);
        let base = id(&doc, "Ink");
        let shade = id(&doc, "Shade");
        doc.apply(doc.attachment_edit(shade,true,false).unwrap()).unwrap();
        let before=doc.clone();
        let undo=doc.apply(doc.delete_layers_edit(&[base]).unwrap()).unwrap();
        assert!(doc.scene().occurrence(base).is_none());
        assert_eq!(doc.scene().occurrence(shade).unwrap().attachment, crate::Attachment::None);
        doc.apply(undo).unwrap();restored(&before,&doc);
        let undo=doc.apply(doc.group_layers_edit(&[base],LayerBlend::Normal,"Group").unwrap()).unwrap();
        assert_eq!(doc.scene().children(Some(id(&doc,"Group"))),[shade,base]);assert_eq!(doc.scene().clipping_base(shade),Some(base));doc.apply(undo).unwrap();restored(&before,&doc);
        insert_paint(&mut doc, "Other", 0, None);
        let before = doc.clone();
        let undo = doc.apply(doc.delete_layers_edit(&[base, shade]).unwrap()).unwrap();
        assert!(doc.scene().occurrence(base).is_none());
        doc.apply(undo).unwrap();
        restored(&before, &doc);
        occurrence_mut(&mut doc, "Shade").locked = true;
        assert!(doc.delete_layers_edit(&[base, shade]).is_err());
        assert!(doc.delete_layers_edit(&[base]).is_err());
    }
    #[test]
    fn grouping_disjoint_rows_preserves_order_and_filter_scope() {
        let mut doc = document([64; 2], &["Filter", "Gap", "Ink", "Below"]);
        effect(&mut doc, "Filter", "exposure");
        let filter = id(&doc, "Filter");
        let ink = id(&doc, "Ink");
        let before = doc.clone();
        let inputs = crate::composite_input_layers(doc.scene(), filter);
        let undo = doc.apply(doc.group_layers_edit(&[ink, filter], LayerBlend::Normal, "Group").unwrap()).unwrap();
        let group = id(&doc, "Group");
        assert_eq!(doc.scene().children(Some(group)), [filter, ink]);
        assert!(doc.scene().occurrence(group).unwrap().passes_through());
        assert_eq!(crate::composite_input_layers(doc.scene(), filter).into_iter().collect::<BTreeSet<_>>(), inputs.into_iter().collect());
        doc.apply(undo).unwrap();
        restored(&before, &doc);
    }
    #[test]
    fn deleting_group_rows_promotes_only_unselected_children_and_protects_scope() {
        let mut doc = document([64; 2], &["Group", "Filter", "Ink", "Below"]);
        nest(&mut doc, "Group", &["Filter", "Ink"]);
        effect(&mut doc, "Filter", "exposure");
        let group = id(&doc, "Group");
        let filter = id(&doc, "Filter");
        let ink = id(&doc, "Ink");
        assert!(doc.delete_layers_edit(&[group]).is_err());
        assert!(doc.ungroup_layer_edit(group).is_err());
        let before = doc.clone();
        let undo = doc.apply(doc.delete_layers_edit(&[group, filter]).unwrap()).unwrap();
        assert!(doc.scene().occurrence(group).is_none());
        assert!(doc.scene().occurrence(filter).is_none());
        assert_eq!(doc.scene().parent(ink), None);
        doc.apply(undo).unwrap();
        restored(&before, &doc);
        occurrence_mut(&mut doc, "Group").blend = LayerBlend::PassThrough;
        let undo = doc.apply(doc.delete_layers_edit(&[group]).unwrap()).unwrap();
        assert_eq!(doc.scene().parent(filter), None);
        assert_eq!(doc.scene().parent(ink), None);
        doc.apply(undo).unwrap();
        occurrence_mut(&mut doc, "Group").opacity = 0.5;
        assert!(doc.delete_layers_edit(&[group]).is_err());
        assert!(doc.delete_layers_edit(&[group, filter, ink]).is_ok());
    }
    fn pass_through_document() -> Document {
        let mut doc = document([64; 2], &["Above", "Group", "Top", "Adjustment", "Inner", "Below", "Ink"]);
        nest(&mut doc, "Group", &["Top", "Adjustment", "Inner"]);
        occurrence_mut(&mut doc, "Group").blend = LayerBlend::PassThrough;
        for name in ["Top", "Inner"] {
            occurrence_mut(&mut doc, name).blend = LayerBlend::Multiply;
        }
        effect(&mut doc, "Adjustment", "exposure");
        doc
    }
    #[test]
    fn pass_through_is_for_groups_and_is_saved_by_a_new_name() {
        let mut doc = pass_through_document();
        assert_eq!(serde_json::to_value(LayerBlend::PassThrough).unwrap(), "PassThrough");
        assert_eq!(LayerBlend::PassThrough.label(), "Pass Through");
        let h = id(&doc, "Above");
        let mut paint = occurrence(&doc, "Above").clone();
        paint.blend = LayerBlend::PassThrough;
        assert_eq!(
            doc.apply(Edit::Occurrence(RecordChange::replace(&doc.artwork.occurrences, h, Some(paint)).unwrap())).unwrap_err().to_string(),
            "Only groups can use Pass Through"
        );
        let group = occurrence(&doc, "Group");
        assert!(group.passes_through());
        let mut clipped = group.clone();
        clipped.attachment = crate::Attachment::Clip;
        assert!(clipped.passes_through());
    }
    #[test]
    fn backdrops_widen_through_pass_through_groups_to_the_nearest_isolated_one() {
        let mut doc = pass_through_document();
        let names_for = |doc: &Document, handles: Vec<OccurrenceHandle>| {
            handles.into_iter().map(|h| doc.scene().occurrence(h).unwrap().name.to_string()).collect::<Vec<_>>()
        };
        let group = id(&doc, "Group");
        let adjustment = id(&doc, "Adjustment");
        assert_eq!(isolated_scope(doc.scene(), Some(group)), None);
        assert_eq!(names_for(&doc, backdrop_layers(doc.scene(), adjustment)), ["Inner", "Below", "Ink", "Paper"]);
        assert_eq!(names_for(&doc, backdrop_layers(doc.scene(), id(&doc, "Top"))), ["Adjustment", "Inner", "Below", "Ink", "Paper"]);
        assert_eq!(
            names_for(&doc, backdrop_layers(doc.scene(), id(&doc, "Above"))),
            ["Group", "Top", "Adjustment", "Inner", "Below", "Ink", "Paper"]
        );
        occurrence_mut(&mut doc, "Adjustment").reference = true;
        assert_eq!(reference_names(&doc), ["Group", "Adjustment", "Inner", "Below", "Ink", "Paper"]);
        occurrence_mut(&mut doc, "Group").blend = LayerBlend::Normal;
        assert_eq!(isolated_scope(doc.scene(), Some(group)), Some(group));
        assert_eq!(names_for(&doc, backdrop_layers(doc.scene(), adjustment)), ["Inner"]);
        assert_eq!(reference_names(&doc), ["Group", "Adjustment", "Inner"]);
        assert!(descends_from(doc.scene(), id(&doc, "Inner"), Some(group)));
        assert!(!descends_from(doc.scene(), id(&doc, "Below"), Some(group)));
    }
    #[test]
    fn pass_through_groups_ungroup_with_any_layers_at_full_opacity_without_a_mask() {
        let mut doc = pass_through_document();
        let group = id(&doc, "Group");
        let before = doc.clone();
        let undo = doc.apply(doc.ungroup_layer_edit(group).unwrap()).unwrap();
        assert!(doc.scene().order().iter().all(|h| doc.scene().parent(*h).is_none()));
        assert_eq!(occurrence(&doc, "Top").blend, LayerBlend::Multiply);
        doc.apply(undo).unwrap();
        restored(&before, &doc);
        for blend in [false, true] {
            let mut doc = before.clone();
            if blend {
                occurrence_mut(&mut doc, "Group").blend = LayerBlend::Normal;
            } else {
                occurrence_mut(&mut doc, "Group").opacity = 0.5;
            }
            assert!(doc.ungroup_layer_edit(group).is_err());
        }
        let mut doc = before.clone();
        add_mask(&mut doc, group, [64; 2], [0; 2]);
        assert!(doc.ungroup_layer_edit(group).is_err());
    }
    #[test]
    fn deletion_moves_exclusive_roots_into_inverse_and_preserves_unplaced_sources() {
        let mut doc = document([64; 2], &["Ink"]);
        let owner = id(&doc, "Ink");
        let SourceTarget::Paint(paint) = target(&doc, "Ink") else { panic!("paint") };
        let mask = add_mask(&mut doc, owner, [64; 2], [0; 2]);
        let unplaced = doc
            .artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource { domain: [64; 2], raster: Default::default(), base: None, operations: Arc::default() },
            )
            .unwrap();
        let before = doc.clone();
        let inverse = doc.apply(doc.delete_layers_edit(&[owner]).unwrap()).unwrap();
        assert!(doc.artwork.paint.get(paint).is_none());
        assert!(doc.artwork.coverage.get(mask).is_none());
        assert!(doc.artwork.paint.get(unplaced).is_some());
        doc.apply(inverse).unwrap();
        restored(&before, &doc);
        assert_eq!(doc.artwork.paint.id(paint), before.artwork.paint.id(paint));
        assert_eq!(doc.artwork.coverage.id(mask), before.artwork.coverage.id(mask));
        assert_eq!(doc.artwork.paint.get(paint), before.artwork.paint.get(paint));
        assert_eq!(doc.artwork.coverage.get(mask), before.artwork.coverage.get(mask));
    }

    fn reference_relationship_roots(scene: SceneView<'_>, roots: &[OccurrenceHandle]) -> Vec<OccurrenceHandle> {
        let mut selected: BTreeSet<_> = roots.iter().copied().collect();
        loop {
            let count = selected.len();
            for &h in scene.order() {
                if selected.contains(&h) {
                    selected.extend(scene.attached_effects(h).iter().copied());
                }
                if scene.clipping_base(h).is_some_and(|base| selected.contains(&base)) {
                    selected.insert(h);
                }
            }
            if count == selected.len() {
                break;
            }
        }
        scene.order().iter().copied().filter(|h| selected.contains(h)).collect()
    }

    fn reference_layer_roots(doc: &Document, selected: &BTreeSet<OccurrenceHandle>) -> Vec<OccurrenceHandle> {
        let scene = doc.scene();
        scene
            .order()
            .iter()
            .copied()
            .filter(|h| selected.contains(h))
            .filter(|h| {
                let mut parent = scene.parent(*h);
                while let Some(p) = parent {
                    if selected.contains(&p) {
                        return false;
                    }
                    parent = scene.parent(p);
                }
                true
            })
            .collect()
    }

    fn reference_can_delete_layers(doc: &Document, selected: &[OccurrenceHandle]) -> bool {
        if selected.is_empty() {
            return false;
        }
        let scene = doc.scene();
        let ids: BTreeSet<_> = selected.iter().copied().collect();
        for &id in &ids {
            if scene.occurrence(id).is_none() || doc.is_locked(id) {
                return false;
            }
        }
        let promote: BTreeSet<_> = scene
            .order()
            .iter()
            .copied()
            .filter(|id| {
                ids.contains(id)
                    && scene.occurrence(*id).is_some_and(|o| o.kind() == LayerKind::Group)
                    && scene.order().iter().any(|h| !ids.contains(h) && crate::descends_from(scene, *h, Some(*id)))
            })
            .collect();
        for &id in &promote {
            if doc.validate_ungroup(id, &ids, &promote).is_err() {
                return false;
            }
        }
        for &h in scene.order() {
            if !ids.contains(&h) && scene.attachment_target(h).is_some_and(|t| ids.contains(&t)) && doc.is_locked(h) {
                return false;
            }
        }
        true
    }

    fn reference_validate_duplicate_layers(doc: &Document, roots: &[OccurrenceHandle]) -> Result<(), DocumentError> {
        if roots.is_empty() {
            return Err(DocumentError::InvalidLayerOperation("Select layers first"));
        }
        let scene = doc.scene();
        let mut subtrees = BTreeSet::new();
        for &r in roots {
            if scene.position(r).is_none() {
                continue;
            }
            subtrees.insert(r);
            for &h in scene.order() {
                if crate::descends_from(scene, h, Some(r)) {
                    subtrees.insert(h);
                }
            }
        }
        let effects: Vec<_> = scene
            .order()
            .iter()
            .copied()
            .filter(|h| scene.effect_owner(*h).is_some_and(|owner| subtrees.contains(&owner)))
            .collect();
        subtrees.extend(effects);
        for h in subtrees {
            if crate::paper::is_paper_layer(scene, h) {
                return Err(DocumentError::ProtectedOccurrence(h));
            }
        }
        for &h in roots {
            scene.occurrence(h).ok_or(DocumentError::MissingOccurrence(h))?;
            if scene.stack(h).is_none() {
                return Err(DocumentError::MissingOccurrence(h));
            }
            if scene.parent(h).is_some_and(|parent| doc.is_locked(parent)) {
                return Err(DocumentError::InvalidLayerOperation("The destination group is locked"));
            }
        }
        Ok(())
    }

    #[test]
    fn selection_paths_match_reference_over_randomized_documents() {
        let mut rng = 0x5eed_cafe_1234_5678u64;
        let mut next_u64 = || -> u64 {
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            rng
        };

        for seed in 0..60u32 {
            let count = 4 + (next_u64() % 10) as usize;
            let names: Vec<String> = (0..count).map(|i| format!("L{seed}_{i}")).collect();
            let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut doc = document([64; 2], &name_refs);

            let mut groups = Vec::new();
            let mut group_idx = 0usize;
            while group_idx + 2 < count {
                if next_u64() % 3 == 0 {
                    let span = (1 + (next_u64() % 3) as usize).min(count - group_idx - 1);
                    let children: Vec<&str> = (1..=span).map(|k| name_refs[group_idx + k]).collect();
                    nest(&mut doc, name_refs[group_idx], &children);
                    groups.push(name_refs[group_idx]);
                    if next_u64() % 2 == 0 {
                        occurrence_mut(&mut doc, name_refs[group_idx]).blend = LayerBlend::PassThrough;
                    }
                    group_idx += span + 1;
                } else {
                    group_idx += 1;
                }
            }

            let mut effects_made = Vec::new();
            for &name in &name_refs {
                if groups.contains(&name) {
                    continue;
                }
                if next_u64() % 4 == 0 {
                    effect(&mut doc, name, "exposure");
                    effects_made.push(name);
                }
            }

            let ordered = doc.ordered_layers().to_vec();
            for &h in &ordered {
                let is_group = doc.scene().occurrence(h).is_some_and(|o| o.kind() == LayerKind::Group);
                if next_u64() % 3 == 0 {
                    let kind = doc.scene().occurrence(h).map(|o| o.kind());
                    if matches!(kind, Some(LayerKind::Paint | LayerKind::Effect)) && !is_group {
                        let _ = doc.attachment_edit(h, true, false).and_then(|e| doc.apply(e));
                    }
                }
            }

            let ordered = doc.ordered_layers().to_vec();
            for &h in &ordered {
                if next_u64() % 4 == 0
                    && let Some(occ) = doc.artwork.occurrences.get_mut(h)
                {
                    occ.locked = true;
                }
            }

            let mut deleted_handle = None;
            if let Some(&victim) = doc
                .ordered_layers()
                .iter()
                .find(|&&h| reference_can_delete_layers(&doc, &[h]))
                && let Ok(edit) = doc.delete_layers_edit(&[victim])
                && doc.apply(edit).is_ok()
            {
                deleted_handle = Some(victim);
            }

            let mut candidates = doc.ordered_layers().to_vec();
            if let Some(d) = deleted_handle {
                candidates.push(d);
            }
            candidates.push(OccurrenceHandle::from_index(999));
            candidates.push(OccurrenceHandle::from_index(candidates.len() as u32 + 17));

            let scene = doc.scene();
            let assert_selection = |selection: &[OccurrenceHandle]| {
                assert_eq!(
                    scene.relationship_roots(selection),
                    reference_relationship_roots(scene, selection),
                    "seed {seed} selection {selection:?}: relationship_roots mismatch"
                );
                let set: BTreeSet<_> = selection.iter().copied().collect();
                assert_eq!(
                    doc.layer_roots(&set),
                    reference_layer_roots(&doc, &set),
                    "seed {seed} selection {selection:?}: layer_roots mismatch"
                );
                assert_eq!(
                    doc.can_delete_layers(selection),
                    reference_can_delete_layers(&doc, selection),
                    "seed {seed} selection {selection:?}: can_delete_layers mismatch"
                );
                assert_eq!(
                    doc.validate_duplicate_layers(selection),
                    reference_validate_duplicate_layers(&doc, selection),
                    "seed {seed} selection {selection:?}: validate_duplicate_layers mismatch"
                );
            };

            assert_selection(&[]);
            for &h in &candidates {
                assert_selection(&[h]);
            }
            for _ in 0..24 {
                let len = 1 + (next_u64() % 6) as usize;
                let selection: Vec<_> = (0..len)
                    .map(|_| candidates[(next_u64() as usize) % candidates.len()])
                    .collect();
                assert_selection(&selection);
            }
        }
    }
}
