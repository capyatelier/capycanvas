//! Shared paint colors and custom wheel geometry. Frontends only draw the
//! wheel and deliver coordinates; they do not own color conversion or policy.
use layer_core::color::{RgbColor, RgbSpace};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod document_tests;
pub(crate) use layer_color::{gamut, okhsv};
mod editor;
mod text;
mod hdr_picker;
mod history;
pub(crate) use history::{ColorHistory, PaintPair};
#[cfg(test)]
mod quick_color_tests;
mod paint_pair;
pub use paint_pair::{PaintPairView, PaintSwatchView};
use hdr_picker::HdrPaint;
pub use layer_color::{ColorHueStop, HdrIntensityArc, okhsv_hue_parameters};
mod bubble;
pub use bubble::{ColorBubbleArc, ColorBubbleLayout};
pub use editor::{
    COLOR_FORM_FAMILIES, ColorEditor, ColorEditorAction, ColorEditorError, ColorEditorMemory, ColorEditorRoute, ColorEditorTarget, ColorEditorView, ColorForm,
    ColorFormChoice, ColorHexNote, ColorHexNoteKind, ColorRowView, ColorScrubSpeed, ColorShapeChoice, ColorStripCorner, ColorStripPlacement, ColorStripView, ColorValueName, ColorValueView,
};
mod form;
pub use form::{ColorValidationCopy, ColorPreview, ColorUiRequest, color_preview, color_validation_localized, color_ui_localized};
mod library;
mod palette_file;
pub use palette_file::{PaletteExport, PaletteFileRequest, PaletteFormat, palette_file};
mod palette_view;
pub use palette_view::{
    PaletteChoiceView, PaletteCommand, PaletteGridLayout, PaletteMenuItem, PaletteMenuTarget, PalettePanelView, PaletteTileView, SwatchSectionView, SwatchSheetView,
    selected_swatch,
};
pub use library::{ColorLibrary, ColorLibraryAction, ColorPalette, ColorReorderPreview, SavedColor};
pub(crate) use library::numbered_name;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    #[default]
    Hsv,
    Hls,
}
/// Field projection is independent of the readout's color model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorShape {
    #[default]
    Circle,
    Square,
    Triangle,
}
impl ColorShape {
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Circle => "layer-color-circle-symbolic",
            Self::Square => "layer-color-square-symbolic",
            Self::Triangle => "layer-color-triangle-symbolic",
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorReadout {
    #[default]
    Shape,
    Rgb,
}
impl ColorReadout {
    pub fn label(self, shape: ColorShape) -> &'static str {
        match (self, shape) {
            (Self::Shape, ColorShape::Circle) => "OKLCH",
            (Self::Shape, ColorShape::Square) => "HSB",
            (Self::Shape, ColorShape::Triangle) => "HLS",
            (Self::Rgb, _) => "RGB",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::Shape => Self::Rgb,
            Self::Rgb => Self::Shape,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Hash, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSlot {
    #[default]
    Foreground,
    Background,
    Transparent,
    /// Paint chosen without replacing either remembered color.
    Temporary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorWheelPart {
    Hue,
    Field,
}
#[derive(Clone, Copy, Debug, PartialEq, Hash, Eq, Serialize, Deserialize)]
pub struct ColorEditContext {
    pub(crate) document: u64,
    pub(crate) epoch: u64,
    pub(crate) color: layer_core::color::DocumentColor,
    pub(crate) mask: Option<layer_core::SelectionTarget>,
    pub(crate) slot: ColorSlot,
    pub(crate) paint_slot: ColorSlot,
    pub(crate) shape: ColorShape,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorMenuContext {
    pub edit: ColorEditContext,
    pub(crate) history: [bool; 2],
}

impl ColorEditContext {
    pub fn for_slot(self, slot: ColorSlot) -> Self { Self { slot, paint_slot: slot, ..self } }
    pub fn for_wheel(self) -> Self { Self { slot: self.paint_slot, ..self } }
    pub(crate) fn same_paint_target(self, other: Self) -> bool {
        (self.document, self.epoch, self.color, self.mask) == (other.document, other.epoch, other.color, other.mask)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorContactKind { Wheel, Intensity }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ColorContactScope {
    id: u64,
    context: ColorEditContext,
    kind: ColorContactKind,
    #[serde(default)]
    pointer: Option<crate::PointerKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    contact: Option<crate::ContactId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bubble: Option<u32>,
}
impl ColorContactScope {
    pub fn new(id: u64, context: ColorEditContext, kind: ColorContactKind) -> Self {
        Self { id, context: if kind == ColorContactKind::Wheel { context.for_wheel() } else { context }, kind, pointer: None, contact: None, bubble: None }
    }
    pub fn by(self, pointer: Option<crate::PointerKind>) -> Self { Self { pointer, ..self } }
    pub fn with_contact(self, contact: Option<crate::ContactId>) -> Self { Self { contact, ..self } }
    pub(crate) fn for_bubble(self, bubble: u32) -> Self { Self { bubble: Some(bubble), ..self } }
    pub(crate) fn bubble(self) -> Option<u32> { self.bubble }
    pub(crate) fn pointer(self) -> Option<crate::PointerKind> { self.pointer }
    pub fn contact(self) -> Option<crate::ContactId> { self.contact }
    pub fn matches(self, context: ColorEditContext) -> bool {
        self.context == if self.kind == ColorContactKind::Wheel { context.for_wheel() } else { context }
    }
    pub(crate) fn same_paint_target(self, context: ColorEditContext) -> bool { self.context.same_paint_target(context) }
    pub(crate) fn accepts(self, action: &ColorAction) -> bool {
        self.context.slot != ColorSlot::Transparent && matches!((self.kind, action),
            (ColorContactKind::Wheel, ColorAction::PickWheel { .. }) |
            (ColorContactKind::Intensity, ColorAction::HdrIntensity { .. }))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
pub enum ColorHeld {
    #[default]
    Field,
    FingerField,
    HueRing,
    Intensity,
}

impl ColorHeld {
    pub(crate) fn of(action: &ColorAction, pointer: Option<crate::PointerKind>) -> Self {
        match (action, pointer) {
            (ColorAction::PickWheel { part: ColorWheelPart::Hue, .. }, _) => Self::HueRing,
            (ColorAction::PickWheel { .. }, Some(crate::PointerKind::Touch)) => Self::FingerField,
            (ColorAction::PickWheel { .. }, _) => Self::Field,
            _ => Self::Intensity,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ColorHold {
    pub before: RgbColor,
    pub held: ColorHeld,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CompareShares {
    pub centered: f32,
    pub finger: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum ColorStageContact {
    Wheel { origin: [f32; 2], size: f32, part: ColorWheelPart },
    Intensity { origin: [f32; 2], size: f32, range: [f32; 2] },
}

impl ColorStageContact {
    pub fn owns_point(wheel: [f32; 4], stage: f32, hdr: bool, point: [f32; 2]) -> bool {
        ColorPanelLayout::circle_contains(wheel, point)
            || hdr && HdrIntensityArc::new(stage).is_some_and(|arc| arc.contains(point))
    }
    pub fn hit(origin: [f32; 2], size: f32, wheel: [f32; 4], shape: ColorShape,
        hdr_range: Option<[f32; 2]>, hdr_sensitive: bool, point: [f32; 2]) -> Option<Self> {
        let wheel_origin = [origin[0] + wheel[0], origin[1] + wheel[1]];
        let local = |o: [f32; 2]| [point[0] - o[0], point[1] - o[1]];
        if let Some(part) = ColorWheelGeometry::new(wheel[2]).and_then(|g| g.hit_shape(local(wheel_origin), shape)) {
            return Some(Self::Wheel { origin: wheel_origin, size: wheel[2], part });
        }
        let range = hdr_range.filter(|_| hdr_sensitive)?;
        HdrIntensityArc::new(size).filter(|arc| arc.contains(local(origin)))?;
        Some(Self::Intensity { origin, size, range })
    }

    pub fn kind(self) -> ColorContactKind {
        match self { Self::Wheel { .. } => ColorContactKind::Wheel, Self::Intensity { .. } => ColorContactKind::Intensity }
    }

    pub fn action(self, point: [f32; 2]) -> Option<ColorAction> {
        let local = |o: [f32; 2]| [point[0] - o[0], point[1] - o[1]];
        Some(match self {
            Self::Wheel { origin, size, part } => ColorAction::PickWheel { part, point: local(origin), size },
            Self::Intensity { origin, size, range } => ColorAction::HdrIntensity { stops: HdrIntensityArc::new(size)?.value(local(origin), range) },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ColorAction {
    QuickColor { white: bool },
    /// Multiply the bounded picker color in linear light, retaining its coordinates.
    HdrIntensity { stops: f32 },
    StepHdrIntensity { steps: i8 },
    SetSlot { slot: ColorSlot, color: RgbColor },
    SetSlotIntensity { slot: ColorSlot, color: RgbColor, stops: f32 },
    Library { action: ColorLibraryAction },
    /// The definition is retained even when outside the document/display gamut.
    Definition {
        color: RgbColor,
    },
    Select {
        slot: ColorSlot,
    },
    /// Switch between transparent paint and the last paint color.
    ToggleTransparent,
    Swap,
    Reset,
    Shape {
        shape: ColorShape,
    },
    ToggleReadout,
    PickWheel {
        part: ColorWheelPart,
        point: [f32; 2],
        size: f32,
    },
    EditorMemory {
        memory: ColorEditorMemory,
        shape: Option<ColorShape>,
    },
    Undo,
    Redo,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorState {
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub temporary: RgbColor,
    /// Coordinate system of the picker, independent of each paint definition.
    rgb_space: RgbSpace,
    pub slot: ColorSlot,
    pub shape: ColorShape,
    pub readout: ColorReadout,
    paint_slot: ColorSlot,
    hues: [f32; 3],
    // RGB cannot identify a unique point at black, white, or an achromatic hue.
    // Retain both projections, independently for each paint, including across saves.
    coordinates: [Option<ColorCoordinates>; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hdr_picker: Option<[HdrPaint; 3]>,
    hdr_depth: layer_core::color::SampleDepth,
    #[serde(default)]
    editor: ColorEditorMemory,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct ColorCoordinates {
    rgb: [f32; 3],
    hsv: [f32; 3],
    hls: [f32; 3],
    okhsv: [f32; 3],
}

/// Derived presentation data for native hosts. Geometry is normalized to a
/// unit square; hosts scale it and render gradients without converting colors.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ColorPanelView {
    pub hdr: bool,
    pub out_of_gamut: bool,
    pub intensity_range: [f32; 2],
    pub document_depth: layer_core::color::SampleDepth,
    pub intensity: f32,
    pub base: RgbColor,
    pub intensity_ramp: Vec<[f32; 4]>,
    pub rendition: Option<layer_core::color::hdr::SdrRendition>,
    pub rgb_space: RgbSpace,
    pub definition: RgbColor,
    pub space: ColorSpace,
    pub shape: ColorShape,
    pub other_shapes: [ColorShape; 2],
    pub readout: ColorReadout,
    pub readout_label: &'static str,
    /// Leading spaces reserve fixed digit cells; hosts use tabular advances.
    pub readout_layout_text: [String; 3],
    pub readout_description: String,
    pub wheel_marker: [f32; 2],
    pub wheel_components: [f32; 3],
    pub wheel_hue_color: [f32; 3],
    pub wheel_hue_marker: [f32; 2],
    pub wheel_hue_start_degrees: f32,
    pub geometry: ColorWheelGeometry,
    /// Opaque marker preview of the remembered paint, including transparent mode.
    pub marker_color: [f32; 3],
    pub components: [ColorComponentView; 3],
    pub front_swatch: ColorSlot,
    pub swatches: [ColorSwatchView; 3],
}
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ColorComponentView {
    pub label: &'static str,
    pub name: std::sync::Arc<str>,
    pub value: f32,
    pub numeric: crate::NumericControl,
}
pub(crate) const PAINT_SLOTS: [(ColorSlot, crate::MessageId); 3] = [
    (ColorSlot::Foreground, crate::MessageId::COMMANDS_FOREGROUND_COLOR),
    (ColorSlot::Background, crate::MessageId::COMMANDS_BACKGROUND_COLOR),
    (ColorSlot::Transparent, crate::MessageId::COMMANDS_TRANSPARENT_PAINT),
];
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ColorSwatchView {
    pub slot: ColorSlot,
    pub label: std::sync::Arc<str>,
    pub rgba: [f32; 4],
    pub selected: bool,
}

impl Default for ColorState {
    fn default() -> Self { Self::new() }
}
impl ColorState {
    pub(crate) fn has_hdr_picker(&self)->bool {self.hdr_picker.is_some()}

    pub(crate) fn paint_slot(&self) -> ColorSlot { self.paint_slot }
    #[cfg(test)]
    fn apply_canonical(&mut self, action: ColorAction) -> Result<(), String> {
        self.apply(action).map_err(|reason| reason.message(&crate::Localizer::shared(crate::UiLanguage::English)))
    }
    pub fn new() -> Self {
        let foreground = RgbColor { linear_rgb: None,
            space: RgbSpace::Srgb,
            rgba: [46. / 255., 46. / 255., 46. / 255., 1.],
        };
        Self {
            foreground,
            background: RgbColor::WHITE,
            temporary: RgbColor::BLACK,
            rgb_space: RgbSpace::Srgb,
            slot: ColorSlot::Foreground,
            shape: ColorShape::Circle,
            readout: ColorReadout::Shape,
            paint_slot: ColorSlot::Foreground,
            hues: [components(foreground.rgba, ColorSpace::Hsv, 0.)[0], 0., 0.],
            coordinates: [None; 3],
            hdr_picker: None,
            hdr_depth: layer_core::color::SampleDepth::F16,
            editor: ColorEditorMemory::default(),
        }
    }
}
impl ColorState {
    pub(crate) fn validate(&self) -> Result<(), String> {
        self.validate_hdr_picker()?;
        self.editor.validate()?;
        for color in [self.foreground, self.background, self.temporary] {
            Self::validate_definition(color)?;
        }
        if self
            .hues
            .iter()
            .any(|v| !v.is_finite() || !(0.0..=360.0).contains(v))
            || self.paint_slot == ColorSlot::Transparent
        {
            return Err("Invalid workspace colors".into());
        }
        for c in self.coordinates.iter().flatten() {
            for (v, space) in [(c.hsv, ColorSpace::Hsv), (c.hls, ColorSpace::Hls)] {
                if v.iter().enumerate().any(|(i, v)| {
                    !v.is_finite() || !(0.0..=if i == 0 { 360. } else { 100. }).contains(v)
                }) || c
                    .rgb
                    .iter()
                    .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
                    || from_components(v, space, 1.)[..3]
                        .iter()
                        .zip(c.rgb)
                        .any(|(a, b)| (a - b).abs() > 0.00002)
                {
                    return Err("Invalid color picker coordinates".into());
                }
            }
            if c.okhsv.iter().enumerate().any(|(i, v)| {
                !v.is_finite() || !(0.0..=if i == 0 { 360. } else { 100. }).contains(v)
            }) || okhsv::to_rgb_in(self.rgb_space, c.okhsv)
                .iter()
                .zip(c.rgb)
                .any(|(a, b)| {
                    (self.rgb_space.decode(*a as f64) - self.rgb_space.decode(b as f64)).abs()
                        > 0.000003
                        || (a - b).abs() > 0.25 / 255.
                })
            {
                return Err("Invalid Okhsv picker coordinates".into());
            }
        }
        Ok(())
    }
    #[cfg(test)]
    pub fn view(&self) -> ColorPanelView {
        self.view_in_localized(RgbSpace::Srgb, &crate::Localizer::shared(crate::UiLanguage::English))
    }
    /// Display values only; picker coordinates and portable definitions retain
    /// their document/source spaces.
    pub fn view_in_localized(&self, display: RgbSpace, localizer: &crate::Localizer) -> ColorPanelView {
        let geometry = ColorWheelGeometry::new(1.).unwrap();
        let components = self.components();
        let names = match self.space() {
            ColorSpace::Hsv => [crate::MessageId::COLOR_FORM_FIELD_HUE, crate::MessageId::COLOR_FORM_FIELD_SATURATION, crate::MessageId::COLOR_FORM_FIELD_VALUE],
            ColorSpace::Hls => [crate::MessageId::COLOR_FORM_FIELD_HUE, crate::MessageId::COLOR_FORM_FIELD_LIGHTNESS, crate::MessageId::COLOR_FORM_FIELD_SATURATION],
        };
        ColorPanelView {
            hdr: self.hdr_picker.is_some(),
            out_of_gamut: self.readout_out_of_gamut(display, false),
            intensity_range: HdrIntensityArc::range(self.hdr_intensity(), self.hdr_depth),
            document_depth: self.hdr_depth,
            intensity: self.hdr_intensity(),
            base: self.picker_base(),
            intensity_ramp: Vec::new(),
            rendition: None,
            rgb_space: self.rgb_space,
            definition: self.definition(),
            space: self.space(),
            shape: self.shape,
            other_shapes: self.other_shapes(),
            readout: self.readout,
            readout_label: self.readout_label(),
            readout_layout_text: self.readout_layout_text(),
            readout_description: self.readout_description_localized(localizer),
            wheel_marker: self.wheel_marker(&geometry),
            wheel_components: self.wheel_components(),
            wheel_hue_color: self.wheel_hue_color_in(self.wheel_components()[0], display),
            wheel_hue_marker: self.wheel_hue_marker(&geometry, self.wheel_components()[0]),
            wheel_hue_start_degrees: self.wheel_hue_start_degrees(),
            geometry,
            marker_color: self.preview_in(self.definition(), display)[..3].try_into().unwrap(),
            components: std::array::from_fn(|i| ColorComponentView {
                label: self.labels()[i],
                name: localizer.text(names[i]),
                value: components[i],
                numeric: Self::component_control(i).unwrap(),
            }),
            front_swatch: self.front_swatch(),
            swatches: {
                let rgba = [
                    self.preview_in(self.foreground, display),
                    self.preview_in(self.background, display),
                    [0.; 4],
                ];
                std::array::from_fn(|i| {
                    let (slot, label) = PAINT_SLOTS[i];
                    ColorSwatchView {
                        slot,
                        label: localizer.text(label),
                        rgba: rgba[i],
                        selected: self.slot == slot,
                    }
                })
            },
        }
    }
    pub fn readout_out_of_gamut(&self, display: RgbSpace, mapped: bool) -> bool {
        let inside=|space| if mapped {self.definition().in_hdr_gamut(space)} else {self.definition().in_gamut(space)};
        !inside(display).unwrap_or(false) || !inside(self.rgb_space).unwrap_or(false)
    }
    pub fn front_swatch(&self) -> ColorSlot {
        match self.paint_slot {
            ColorSlot::Background => ColorSlot::Background,
            _ => ColorSlot::Foreground,
        }
    }
    pub fn definition(&self) -> RgbColor {
        match self.paint_slot {
            ColorSlot::Background => self.background,
            ColorSlot::Temporary => self.temporary,
            _ => self.foreground,
        }
    }
    pub fn primary_for(&self, brush: &layer_core::BrushSnapshot) -> RgbColor {
        if brush.color_dynamics.secondary_color_source == layer_core::SecondColorSource::ColorPanel
            && brush.uses_second_color()
        {
            match self.paint_slot {
                ColorSlot::Temporary => self.temporary,
                _ => self.foreground,
            }
        } else {
            self.definition()
        }
    }
    pub fn load_paint(&self, brush: &mut layer_core::BrushSnapshot, space: RgbSpace) -> Result<(), String> {
        brush.color_rgba_linear = self.primary_for(brush).linear_in(space)?;
        if brush.color_dynamics.secondary_color_source == layer_core::SecondColorSource::ColorPanel && brush.uses_second_color() {
            brush.color_dynamics.secondary_color_rgba_linear = self.background.linear_in(space)?;
        }
        Ok(())
    }
    pub fn rgb_space(&self) -> RgbSpace {
        self.rgb_space
    }
    /// Switching documents changes picker coordinates, never the paint definition.
    pub fn set_rgb_space(&mut self, space: RgbSpace) -> Result<(), String> {
        self.validate()?;
        if space != self.rgb_space {
            self.rgb_space = space;
            self.coordinates = [None; 3];
        }
        Ok(())
    }
    fn validate_definition(color: RgbColor) -> Result<(), String> {
        color.validate_working_spaces()
    }
    /// Exact definition expressed in the picker's RGB space, without clipping.
    pub fn rgba(&self) -> [f32; 4] {
        self.definition()
            .encoded_in(self.rgb_space)
            .expect("validated paint color")
    }
    fn picker_rgba(&self) -> [f32; 4] {
        self.picker_base().encoded_in(self.rgb_space).expect("validated picker color").map(|v| v.clamp(0., 1.))
    }
    /// Explicit SDR fallback for hosts whose widget colors are sRGB.
    pub fn preview(&self, color: RgbColor) -> [f32; 4] {
        self.preview_in(color, RgbSpace::Srgb)
    }
    pub fn preview_in(&self, color: RgbColor, display: RgbSpace) -> [f32; 4] {
        color
            .encoded_in(display)
            .expect("validated paint color")
            .map(|v| v.clamp(0., 1.))
    }
    pub fn transparent(&self) -> bool {
        self.slot == ColorSlot::Transparent
    }
    fn index(&self) -> usize {
        match self.paint_slot { ColorSlot::Background => 1, ColorSlot::Temporary => 2, _ => 0 }
    }
    pub fn space(&self) -> ColorSpace {
        if self.shape == ColorShape::Triangle {
            ColorSpace::Hls
        } else {
            ColorSpace::Hsv
        }
    }
    pub fn components(&self) -> [f32; 3] {
        self.components_in(self.space())
    }
    fn components_in(&self, space: ColorSpace) -> [f32; 3] {
        if let Some(c) = self.coordinates[self.index()]
            && c.rgb == self.picker_rgba()[..3]
        {
            return if space == ColorSpace::Hsv {
                c.hsv
            } else {
                c.hls
            };
        }
        components(self.picker_rgba(), space, self.hues[self.index()])
    }
    /// Circle controls use Okhsv; the square and triangle use HSV and HLS.
    pub fn wheel_components(&self) -> [f32; 3] {
        if self.shape == ColorShape::Circle {
            self.okhsv_components()
        } else {
            self.components()
        }
    }
    fn okhsv_components(&self) -> [f32; 3] {
        if let Some(c) = self.coordinates[self.index()]
            && c.rgb == self.picker_rgba()[..3]
        {
            return c.okhsv;
        }
        let fallback =
            okhsv::from_rgb_in(self.rgb_space, hue_color(self.hues[self.index()]), 0.)[0];
        okhsv::from_rgb_in(
            self.rgb_space,
            self.picker_rgba()[..3].try_into().unwrap(),
            fallback,
        )
    }
    pub fn wheel_hue_color_in(&self, hue: f32, display: RgbSpace) -> [f32; 3] {
        if self.shape == ColorShape::Circle {
            // The perceptual reference guide remains sRGB-defined. Its display
            // transform is separate from the full document-gamut field.
            display_rgb(RgbSpace::Srgb, display, okhsv::hue_preview(hue))
        } else {
            display_rgb(self.rgb_space, display, hue_color(hue))
        }
    }
    /// Complete field evaluation precedes the display transform. View pixels
    /// never replace portable definitions or the document's paint coordinates.
    pub fn render_field(&self, side: u32, rgba: &mut [u8]) -> bool {
        self.render_field_in(side, RgbSpace::Srgb, rgba)
    }
    pub fn render_field_in(&self, side: u32, display: RgbSpace, rgba: &mut [u8]) -> bool {
        render_color_field(side, self.shape, self.wheel_components()[0], self.rgb_space, display, rgba)
    }
    /// Only the Okhsv circle rotates: its RGB blue hue is about 264 degrees,
    /// compared with HSV's 240. Keep legacy host geometry and HSV/HLS unchanged.
    pub fn wheel_hue_start_degrees(&self) -> f32 {
        ColorWheelGeometry::HUE_START_DEGREES
            - if self.shape == ColorShape::Circle {
                24.
            } else {
                0.
            }
    }
    pub fn wheel_hue_marker(&self, geometry: &ColorWheelGeometry, hue: f32) -> [f32; 2] {
        geometry.hue_marker(
            hue + self.wheel_hue_start_degrees() - ColorWheelGeometry::HUE_START_DEGREES,
        )
    }
    pub fn wheel_hue_at(&self, geometry: &ColorWheelGeometry, point: [f32; 2]) -> f32 {
        (geometry.hue_at(point) - self.wheel_hue_start_degrees()
            + ColorWheelGeometry::HUE_START_DEGREES)
            .rem_euclid(360.)
    }
    pub fn wheel_hue_stops(&self) -> &'static [ColorHueStop] {
        Self::hue_stops(self.shape, self.rgb_space)
    }
    pub fn hue_stops(shape: ColorShape, space: RgbSpace) -> &'static [ColorHueStop] {
        static OKHSV: std::sync::LazyLock<Vec<ColorHueStop>> =
            std::sync::LazyLock::new(okhsv::hue_stops);
        static HSV: std::sync::LazyLock<[Vec<ColorHueStop>; 4]> = std::sync::LazyLock::new(|| {
            RgbSpace::ALL.map(|space| {
                // Working-RGB interpolation followed by conversion is nonlinear
                // in display RGB. Dense stops avoid interpolating clipped corners.
                (0..=3600)
                    .map(|i| ColorHueStop {
                        offset: i as f32 / 3600.,
                        color: display_rgb(space, RgbSpace::Srgb, hue_color(i as f32 / 10.)),
                    })
                    .collect()
            })
        });
        if shape == ColorShape::Circle {
            &OKHSV
        } else {
            &HSV[RgbSpace::ALL
                .iter()
                .position(|s| *s == space)
                .unwrap()]
        }
    }
    pub fn labels(&self) -> [&'static str; 3] {
        match self.space() {
            ColorSpace::Hsv => ["H", "S", "V"],
            ColorSpace::Hls => ["H", "L", "S"],
        }
    }
    pub fn component_control(index: usize) -> Option<crate::NumericControl> {
        (index < 3).then(|| {
            crate::NumericControl::number(0.0, if index == 0 { 360.0 } else { 100.0 }, 1.0, 0)
        })
    }
    pub fn set_rgba(&mut self, rgba: [f32; 4]) -> Result<(), String> {
        if !rgba
            .into_iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(&v))
        {
            return Err("Color components must be between 0 and 1".into());
        }
        self.set_color(RgbColor::new(self.rgb_space, rgba)?)
    }
    pub fn set_color(&mut self, color: RgbColor) -> Result<(), String> {
        Self::validate_definition(color)?;
        let paint = self.hdr_picker.map(|_| HdrPaint::from_color(color, self.rgb_space)).transpose()?;
        self.set_color_with_picker(color, paint)
    }
    fn set_color_with_picker(&mut self, color: RgbColor, paint: Option<HdrPaint>) -> Result<(), String> {
        Self::validate_definition(color)?;
        if self.hdr_picker.is_some() {
            layer_core::color::hdr::validate_pixel(self.hdr_depth, color.linear_in(self.rgb_space)?).map_err(str::to_string)?;
        }
        let rgba = paint.map_or(color, |p| p.base).encoded_in(self.rgb_space)?.map(|v| v.clamp(0., 1.));
        let index = self.index();
        let old_hsv = self.components_in(ColorSpace::Hsv);
        let old_hls = self.components_in(ColorSpace::Hls);
        let old_okhsv = self.okhsv_components();
        let same_rgb = rgba[..3] == self.picker_rgba()[..3];
        let mut hsv = if same_rgb {
            old_hsv
        } else {
            components(rgba, ColorSpace::Hsv, old_hsv[0])
        };
        let mut hls = if same_rgb {
            old_hls
        } else {
            components(rgba, ColorSpace::Hls, old_hls[0])
        };
        let mut okhsv = if same_rgb {
            old_okhsv
        } else {
            okhsv::from_rgb_in(self.rgb_space, rgba[..3].try_into().unwrap(), old_okhsv[0])
        };
        if okhsv[2] == 0. {
            okhsv[1] = old_okhsv[1];
        }
        if hsv[2] == 0. {
            hsv[1] = old_hsv[1];
        }
        if hls[1] == 0. || hls[1] == 100. {
            hls[2] = old_hls[2];
        }
        self.hues[index] = hsv[0];
        self.coordinates[index] = Some(ColorCoordinates {
            rgb: rgba[..3].try_into().unwrap(),
            hsv,
            hls,
            okhsv,
        });
        match self.paint_slot {
            ColorSlot::Background => self.background = color,
            ColorSlot::Temporary => self.temporary = color,
            _ => self.foreground = color,
        }
        self.slot = self.paint_slot;
        if let (Some(paints), Some(paint)) = (&mut self.hdr_picker, paint) { paints[index] = paint; }
        Ok(())
    }
    fn set_components(&mut self, mut values: [f32; 3]) -> Result<(), ColorEditorError> {
        values[0] = values[0].rem_euclid(360.);
        self.set_picker_rgba(from_components(values, self.space(), self.rgba()[3]))?;
        let index = self.index();
        let hsv = self.space() == ColorSpace::Hsv;
        let c = self.coordinates[index].as_mut().unwrap();
        if hsv {
            c.hsv = values;
        } else {
            c.hls = values;
        }
        // Conversion noise and powerless hues must not move the hue marker.
        c.hsv[0] = values[0];
        c.hls[0] = values[0];
        self.hues[index] = values[0];
        Ok(())
    }
    fn set_okhsv(&mut self, mut values: [f32; 3]) -> Result<(), ColorEditorError> {
        values[0] = values[0].rem_euclid(360.);
        let [r, g, b] = okhsv::to_rgb_in(self.rgb_space, values);
        self.set_picker_rgba([r, g, b, self.rgba()[3]])?;
        let index = self.index();
        let coordinates = self.coordinates[index].as_mut().unwrap();
        coordinates.okhsv = values;
        if values[1] == 0. || values[2] == 0. {
            // Gray/black cannot carry hue in RGB. Keep the ordinary HSB/HLS
            // readout in step with explicit hue changes made on the Okhsv ring.
            let [r, g, b] = okhsv::to_rgb_in(self.rgb_space, [values[0], 100., 100.]);
            let hue = components([r, g, b, 1.], ColorSpace::Hsv, self.hues[index])[0];
            coordinates.hsv[0] = hue;
            coordinates.hls[0] = hue;
            self.hues[index] = hue;
        }
        Ok(())
    }
    pub fn apply(&mut self, action: ColorAction) -> Result<(), ColorEditorError> {
        match action {
            ColorAction::QuickColor { white } => {
                if matches!(self.slot, ColorSlot::Transparent | ColorSlot::Temporary) {
                    self.paint_slot = ColorSlot::Temporary;
                }
                self.set_color(if white { RgbColor::WHITE } else { RgbColor::BLACK })?;
            }
            ColorAction::HdrIntensity { stops } => self.set_hdr_intensity(stops)?,
            ColorAction::StepHdrIntensity { steps } => {
                let live = self.hdr_intensity();
                let [min, max] = HdrIntensityArc::range(live, self.hdr_depth());
                let next = f64::from(live) + f64::from(steps) * HdrIntensityArc::STEP;
                self.set_hdr_intensity(next.clamp(f64::from(min), f64::from(max)) as f32)?;
            }
            ColorAction::SetSlotIntensity { slot, color, stops } => {
                if slot == ColorSlot::Transparent { return Err("Choose foreground or background".into()); }
                if self.hdr_picker.is_none() { return Err("HDR intensity requires an HDR drawing".into()); }
                Self::validate_definition(color)?;
                hdr_picker::validate_intensity(self.hdr_depth, stops)?;
                let paint = HdrPaint::at_intensity(color, self.rgb_space, stops)?;
                layer_core::color::hdr::validate_pixel_typed(self.hdr_depth, color.linear_in(self.rgb_space)?)?;
                self.paint_slot = slot;
                // Accepting an untouched draft retains exact base coordinates too.
                if self.definition() != color || self.hdr_intensity() != stops {
                    self.set_color_with_picker(color, Some(paint))?;
                }
                self.slot = slot;
            }
            ColorAction::SetSlot { slot, color } => {
                if slot == ColorSlot::Transparent { return Err("Choose foreground or background".into()); }
                Self::validate_definition(color)?;
                self.paint_slot = slot;
                self.set_color(color)?;
            }
            ColorAction::Library { .. } => {
                return Err("Palette actions require an editing session".into());
            }
            ColorAction::Undo | ColorAction::Redo => {
                return Err("Color history requires an editing session".into());
            }
            ColorAction::Definition { color } => self.set_color(color)?,
            ColorAction::ToggleReadout => self.readout = self.readout.next(),
            ColorAction::Shape { shape } => {
                self.readout = ColorReadout::Shape;
                self.shape = shape;
            }
            ColorAction::PickWheel { part, point, size } => {
                let g = ColorWheelGeometry::new(size).ok_or("Invalid color wheel size")?;
                if !point.into_iter().all(f32::is_finite) {
                    return Err("Invalid color wheel position".into());
                }
                if self.shape == ColorShape::Circle {
                    let mut values = self.okhsv_components();
                    match part {
                        ColorWheelPart::Hue => values[0] = self.wheel_hue_at(&g, point),
                        ColorWheelPart::Field => {
                            let [s, v] = g.disc_snap(point).unwrap_or_else(|| g.disc_components(point));
                            values[1] = s * 100.;
                            values[2] = v * 100.;
                        }
                    }
                    self.set_okhsv(values)?;
                } else {
                    self.pick_field(part, point, &g)?;
                }
            }
            ColorAction::Select { slot } => {
                self.slot = slot;
                if slot != ColorSlot::Transparent {
                    self.paint_slot = slot;
                }
            }
            ColorAction::ToggleTransparent => {
                self.slot = if self.slot == ColorSlot::Transparent { self.paint_slot } else { ColorSlot::Transparent };
            }
            ColorAction::EditorMemory { memory, shape } => {
                memory.validate()?;
                self.editor = memory;
                if let Some(shape) = shape { self.shape = shape; }
            }
            ColorAction::Swap => {
                std::mem::swap(&mut self.foreground, &mut self.background);
                self.hues.swap(0, 1);
                self.coordinates.swap(0, 1);
                if let Some(paints) = &mut self.hdr_picker { paints.swap(0, 1); }
            }
            ColorAction::Reset => {
                self.paint_slot = ColorSlot::Background;
                self.set_color(RgbColor::WHITE)?;
                self.paint_slot = ColorSlot::Foreground;
                self.set_color(RgbColor::BLACK)?;
            }
        }
        Ok(())
    }
    fn pick_field(&mut self, part: ColorWheelPart, point: [f32; 2], geometry: &ColorWheelGeometry) -> Result<(), ColorEditorError> {
        let mut values = self.components();
        match part {
            ColorWheelPart::Hue => {
                values[0] = geometry.hue_at(point);
                self.set_components(values)
            }
            ColorWheelPart::Field if self.space() == ColorSpace::Hsv => {
                let [s, v] = geometry.square_components(point);
                values[1] = s * 100.;
                values[2] = v * 100.;
                self.set_components(values)
            }
            ColorWheelPart::Field => {
                let weights = triangle_weights(geometry.triangle, point);
                let hue = hue_color(values[0]);
                let mut rgba = self.rgba();
                for c in 0..3 {
                    rgba[c] = weights[0] + weights[2] * hue[c];
                }
                self.set_picker_rgba(rgba)
            }
        }
    }
    pub fn other_shapes(&self) -> [ColorShape; 2] {
        match self.shape {
            ColorShape::Circle => [ColorShape::Square, ColorShape::Triangle],
            ColorShape::Square => [ColorShape::Circle, ColorShape::Triangle],
            ColorShape::Triangle => [ColorShape::Circle, ColorShape::Square],
        }
    }
    pub fn readout_label(&self) -> &'static str {
        self.readout.label(self.shape)
    }
    pub fn wheel_marker(&self, g: &ColorWheelGeometry) -> [f32; 2] {
        if self.shape == ColorShape::Circle {
            let [_, s, v] = self.wheel_components();
            g.disc_marker([s / 100., v / 100.])
        } else {
            self.marker(g)
        }
    }
    pub fn readout_values(&self) -> [f32; 3] {
        match self.readout {
            ColorReadout::Shape if self.shape == ColorShape::Circle => okhsv::to_oklch_in(
                self.rgb_space,
                self.rgba()[..3].try_into().unwrap(),
                self.okhsv_components()[0],
            ),
            ColorReadout::Shape => self.components(),
            ColorReadout::Rgb => self.rgba()[..3]
                .try_into()
                .map(|c: [f32; 3]| c.map(|v| v * 255.))
                .unwrap(),
        }
    }
    pub fn readout_text(&self) -> [String; 3] {
        let values = self.readout_values();
        let v = values.map(|v| v.round() as i32);
        match self.readout {
            ColorReadout::Shape if self.shape == ColorShape::Circle => [
                format!("{}%", v[0]),
                format!("{:.3}", values[1]),
                format!("{}°", v[2] % 360),
            ],
            ColorReadout::Shape => [
                format!("{}°", v[0] % 360),
                format!("{}%", v[1]),
                format!("{}%", v[2]),
            ],
            ColorReadout::Rgb => v.map(|v| v.to_string()),
        }
    }
    pub fn picker_description_localized(&self, display: RgbSpace, hdr: bool, localizer: &crate::Localizer) -> String {
        let gamut = color_validation_localized(self.definition(), self.rgb_space(), display, hdr, localizer).unwrap_or_default();
        format!("{}. {}", gamut, self.readout_description_localized(localizer))
    }
    pub fn readout_description_localized(&self, localizer: &crate::Localizer) -> String {
        use crate::MessageId as M;
        let names = match (self.readout, self.shape) {
            (ColorReadout::Shape, ColorShape::Circle) => [M::COLOR_FORM_FIELD_LIGHTNESS, M::COLOR_FORM_FIELD_CHROMA, M::COLOR_FORM_FIELD_HUE],
            (ColorReadout::Shape, ColorShape::Square) => [M::COLOR_FORM_FIELD_HUE, M::COLOR_FORM_FIELD_SATURATION, M::COLOR_FORM_FIELD_VALUE],
            (ColorReadout::Shape, ColorShape::Triangle) => [M::COLOR_FORM_FIELD_HUE, M::COLOR_FORM_FIELD_LIGHTNESS, M::COLOR_FORM_FIELD_SATURATION],
            (ColorReadout::Rgb, _) => [M::SETTINGS_RED, M::SETTINGS_GREEN, M::SETTINGS_BLUE],
        }.map(|id| localizer.text(id));
        let v = self.readout_text();
        format!("{}: {} {}, {} {}, {} {} · {}", self.readout_label(), names[0], v[0], names[1], v[1], names[2], v[2], localizer.text(M::NATIVE_COLOR_SWITCH_READOUT))
    }
    #[cfg(test)]
    pub fn readout_description(&self) -> String {
        let v = self.readout_text();
        let shape = self.shape;
        let names = match (self.readout, shape) {
            (ColorReadout::Shape, ColorShape::Circle) => ["Lightness", "Chroma", "Hue"],
            (ColorReadout::Shape, ColorShape::Square) => ["Hue", "Saturation", "Brightness"],
            (ColorReadout::Shape, ColorShape::Triangle) => ["Hue", "Lightness", "Saturation"],
            (ColorReadout::Rgb, _) => ["Red", "Green", "Blue"],
        };
        format!(
            "{}: {} {}, {} {}, {} {}. Switch to {}",
            self.readout_label(),
            names[0],
            v[0],
            names[1],
            v[1],
            names[2],
            v[2],
            self.readout.next().label(shape),
        )
    }
    pub fn readout_layout_text(&self) -> [String; 3] {
        let widths = match self.readout {
            ColorReadout::Shape if self.shape == ColorShape::Circle => [4, 5, 4],
            ColorReadout::Shape => [4; 3],
            ColorReadout::Rgb => [3; 3],
        };
        let texts = self.readout_text();
        std::array::from_fn(|i| format!("{:>width$}", texts[i], width = widths[i]))
    }
    pub fn marker(&self, geometry: &ColorWheelGeometry) -> [f32; 2] {
        let [_, a, b] = self.components();
        match self.space() {
            ColorSpace::Hsv => [
                geometry.square[0] + a / 100. * geometry.square[2],
                geometry.square[1] + (1. - b / 100.) * geometry.square[2],
            ],
            ColorSpace::Hls => {
                let light = a / 100.;
                let chroma = b / 100. * (1. - (2. * light - 1.).abs());
                let white = light - chroma * 0.5;
                let weights = [white, 1. - white - chroma, chroma];
                std::array::from_fn(|axis| {
                    (0..3)
                        .map(|i| weights[i] * geometry.triangle[i][axis])
                        .sum()
                })
            }
        }
    }
}

/// Hue in degrees, remaining components in percent; alpha is independent.
fn components(rgba: [f32; 4], space: ColorSpace, previous_hue: f32) -> [f32; 3] {
    let [r, g, b, _] = rgba;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-6 {
        previous_hue
    } else if max == r {
        60. * ((g - b) / d).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / d + 2.)
    } else {
        60. * ((r - g) / d + 4.)
    };
    match space {
        ColorSpace::Hsv => [h, if max > 0. { d / max * 100. } else { 0. }, max * 100.],
        ColorSpace::Hls => {
            let light = (max + min) * 0.5;
            [
                h,
                light * 100.,
                if d > 1e-6 {
                    // A normalized HDR base often reaches RGB 1 exactly.
                    // Float32 cancellation can otherwise produce S=100.000015
                    // and make a valid paint color impossible to save in a workspace.
                    (d / (1. - (2. * light - 1.).abs()) * 100.).min(100.)
                } else {
                    0.
                },
            ]
        }
    }
}
fn from_components([h, a, b]: [f32; 3], space: ColorSpace, alpha: f32) -> [f32; 4] {
    let (chroma, offset) = match space {
        ColorSpace::Hsv => {
            let c = a / 100. * b / 100.;
            (c, b / 100. - c)
        }
        ColorSpace::Hls => {
            let c = (1. - (2. * a / 100. - 1.).abs()) * b / 100.;
            (c, a / 100. - c * 0.5)
        }
    };
    let hue = hue_color(h);
    [
        hue[0] * chroma + offset,
        hue[1] * chroma + offset,
        hue[2] * chroma + offset,
        alpha,
    ]
    .map(|v| v.clamp(0., 1.))
}
fn hue_color(hue: f32) -> [f32; 3] {
    let h = hue.rem_euclid(360.) / 60.;
    let x = 1. - (h.rem_euclid(2.) - 1.).abs();
    match h as u32 {
        0 => [1., x, 0.],
        1 => [x, 1., 0.],
        2 => [0., 1., x],
        3 => [0., x, 1.],
        4 => [x, 0., 1.],
        _ => [1., 0., x],
    }
}

fn display_rgb(space: RgbSpace, display: RgbSpace, rgb: [f32; 3]) -> [f32; 3] {
    space
        .convert(display, rgb.map(f64::from))
        .map(|v| v.clamp(0., 1.) as f32)
}

#[inline]
fn raster_len(side: u32) -> Option<usize> {
    (side as usize).checked_mul(side as usize)?.checked_mul(4)
}

/// Opaque display pixels for hosts that cache the hue guide instead of using a
/// native conic gradient. The host clips its antialiased ring silhouette.
pub fn render_hue_guide_in(side: u32, shape: ColorShape, space: RgbSpace, display: RgbSpace, rgba: &mut [u8]) -> bool {
    if side == 0 || raster_len(side) != Some(rgba.len()) {
        return false;
    }
    for (pixel, color) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(hue_guide_pixels(side, shape, space, display, false)) {
        *pixel = color.map(|v| (v * 255.).round().clamp(0., 255.) as u8);
    }
    true
}

/// Antialiased display-encoded RGBA16F ring with straight alpha.
pub fn render_hue_ring_f16_in(side: u32, shape: ColorShape, space: RgbSpace, display: RgbSpace, rgba: &mut [u8]) -> bool {
    if side == 0 || raster_len(side).and_then(|n| n.checked_mul(2)) != Some(rgba.len()) {
        return false;
    }
    for (pixel, color) in rgba.as_chunks_mut::<8>().0.iter_mut().zip(hue_guide_pixels(side, shape, space, display, true)) {
        for (channel, value) in pixel.as_chunks_mut::<2>().0.iter_mut().zip(color) {
            *channel = layer_core::color::f16::from_f32(value).to_bits().to_ne_bytes();
        }
    }
    true
}

fn hue_guide_pixels(side: u32, shape: ColorShape, space: RgbSpace, display: RgbSpace, ring: bool) -> impl Iterator<Item = [f32; 4]> {
    let geometry = ColorWheelGeometry::new(side as f32).unwrap();
    let mut state = ColorState::default();
    state.set_rgb_space(space).unwrap();
    state.apply(ColorAction::Shape { shape }).unwrap();
    let stops = if display == RgbSpace::Srgb {
        std::borrow::Cow::Borrowed(state.wheel_hue_stops())
    } else {
        std::borrow::Cow::Owned(okhsv::hue_stops_in(|hue| state.wheel_hue_color_in(hue, display)))
    };
    (0..side as usize * side as usize).map(move |index| {
        let point = [
            (index % side as usize) as f32 + 0.5,
            (index / side as usize) as f32 + 0.5,
        ];
        let alpha = if ring {
            let radius = (point[0] - geometry.center[0]).hypot(point[1] - geometry.center[1]);
            (radius - geometry.inner + 0.5).clamp(0., 1.) * (geometry.outer - radius + 0.5).clamp(0., 1.)
        } else { 1. };
        if alpha == 0. { return [0.; 4]; }
        let offset = state.wheel_hue_at(&geometry, point) / 360.;
        let upper = stops
            .partition_point(|stop| stop.offset < offset)
            .clamp(1, stops.len() - 1);
        let (a, b) = (stops[upper - 1], stops[upper]);
        let t = (offset - a.offset) / (b.offset - a.offset);
        let [r, g, b] = std::array::from_fn(|c| a.color[c] + t * (b.color[c] - a.color[c]));
        [r, g, b, alpha]
    })
}

pub fn render_color_field(side: u32, shape: ColorShape, hue: f32, space: RgbSpace, display: RgbSpace, rgba: &mut [u8]) -> bool {
    match shape {
        ColorShape::Circle => render_okhsv_disc_in(side, hue, space, display, rgba),
        ColorShape::Square => render_hsv_field_in(side, hue, space, display, rgba),
        ColorShape::Triangle => render_hls_field_in(side, hue, space, display, rgba),
    }
}

fn render_hsv_field_in(
    side: u32,
    hue: f32,
    space: RgbSpace,
    display: RgbSpace,
    rgba: &mut [u8],
) -> bool {
    if side == 0 || !hue.is_finite() || raster_len(side) != Some(rgba.len()) {
        return false;
    }
    let geometry = ColorWheelGeometry::new(side as f32).unwrap();
    for (index, pixel) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let point = [
            (index % side as usize) as f32 + 0.5,
            (index / side as usize) as f32 + 0.5,
        ];
        let [s, v] = geometry.square_components(point);
        let color = from_components([hue, s * 100., v * 100.], ColorSpace::Hsv, 1.);
        let rgb = display_rgb(space, display, [color[0], color[1], color[2]]);
        for c in 0..3 {
            pixel[c] = (rgb[c] * 255.).round() as u8;
        }
        pixel[3] = 255;
    }
    true
}

/// Display-encoded RGBA8 for the HLS field, at physical pixel centers. Hosts
/// cache this by hue and pixel size; markers and the hue ring stay independent.
/// Transparent pixels outside the triangle have zero RGB. No allocation occurs.
fn render_hls_field_in(
    side: u32,
    hue: f32,
    space: RgbSpace,
    display: RgbSpace,
    rgba: &mut [u8],
) -> bool {
    if side == 0 || !hue.is_finite() || raster_len(side) != Some(rgba.len()) {
        return false;
    }
    rgba.fill(0);
    let scale = side as f32;
    let triangle = ColorWheelGeometry::new(scale).unwrap().triangle;
    let color = hue_color(hue);
    let left = triangle[0][0].floor() as u32;
    let right = triangle[2][0].ceil().min(scale) as u32;
    let top = triangle[0][1].floor() as u32;
    let bottom = triangle[1][1].ceil().min(scale) as u32;
    for y in top..bottom {
        for x in left..right {
            let weights = barycentric(triangle, [x as f32 + 0.5, y as f32 + 0.5]);
            if weights.into_iter().any(|w| w < -1e-5) {
                continue;
            }
            let pixel = &mut rgba[((y as usize * side as usize + x as usize) * 4)..][..4];
            let rgb = display_rgb(space, display, color.map(|v| weights[0] + weights[2] * v));
            for channel in 0..3 {
                pixel[channel] = (rgb[channel] * 255.).round() as u8;
            }
            pixel[3] = 255;
        }
    }
    true
}

/// Opaque display pixels for the Okhsv disc. The host clips the smooth circle
/// edge and caches by hue and physical size. A two-pixel apron extends to the
/// rim; pixels farther outside the host clip are opaque black.
fn render_okhsv_disc_in(
    side: u32,
    hue: f32,
    space: RgbSpace,
    display: RgbSpace,
    rgba: &mut [u8],
) -> bool {
    if side == 0 || !hue.is_finite() || raster_len(side) != Some(rgba.len()) {
        return false;
    }
    let g = ColorWheelGeometry::new(side as f32).unwrap();
    let hue = okhsv::RasterHue::new_in(hue, space, display);
    for p in rgba.as_chunks_mut::<4>().0 {
        p.copy_from_slice(&[0, 0, 0, 255]);
    }
    let radius = g.disc_radius() + 2.;
    let start = (g.center[0] - radius).floor().max(0.) as u32;
    let end = (g.center[0] + radius).ceil().min(side as f32) as u32;
    for y in start..end {
        for x in start..end {
            let point = [x as f32 + 0.5, y as f32 + 0.5];
            if (point[0] - g.center[0]).powi(2) + (point[1] - g.center[1]).powi(2) > radius * radius
            {
                continue;
            }
            let [s, v] = g.disc_components(point);
            let [r, g, b] = hue.rgb8(s, v);
            let offset = (y as usize * side as usize + x as usize) * 4;
            rgba[offset..offset + 4].copy_from_slice(&[r, g, b, 255]);
        }
    }
    true
}

/// A color wheel and compact footer, down to four tiles (128px after insets).
/// Arrays are x/y/width/height in host logical pixels. Only the paint pair overlaps.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct ColorPanelLayout {
    pub wheel: [f32; 4],
    pub foreground: [f32; 4],
    pub background: [f32; 4],
    pub transparent: [f32; 4],
    pub swap: [f32; 4],
    pub edit: [f32; 4],
    pub shapes: [[f32; 4]; 2],
    pub shape_rotations: [f32; 2],
    pub readout: [f32; 4],
    pub readout_radius: f32,
    pub intensity_caption: ColorArcCaption,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ColorPanelFit {
    pub size: f32,
    pub height: f32,
    pub natural_height: f32,
    #[serde(flatten)]
    pub layout: ColorPanelLayout,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct ColorArcCaption {
    pub center: [f32; 2],
    pub radius: f32,
    pub min_angle: f32,
    pub max_angle: f32,
    pub font_size: f32,
}
impl ColorArcCaption {
    const BOTTOM: f32 = 4.;
    pub const FONT_FAMILY: &str = "Adwaita Sans";
    pub fn font_size(size: f32) -> f32 { (size * 0.044).clamp(9., 12.) }
    pub fn drawer_font_size(size: f32) -> f32 {
        (size / 20.).clamp(9., 12.)
    }
    fn new(center: [f32; 2], mut radius: f32, font_size: f32, controls: [[f32; 4]; 4]) -> Self {
        loop {
            let (mut min_angle, mut max_angle) = (0f32, std::f32::consts::PI);
            for [x, y, width, height] in controls {
                let dx = x + width * 0.5 - center[0];
                let dy = y + height * 0.5 - center[1];
                let distance = dx.hypot(dy);
                let clearance = width.max(height) * 0.5 + 4.;
                let nearest = (distance * distance - clearance * clearance).max(0.).sqrt()
                    .clamp(radius - font_size, radius + 4.);
                let cosine = (distance * distance + nearest * nearest - clearance * clearance) / (2. * distance * nearest);
                if cosine >= 1. { continue; }
                let angle = dy.atan2(dx);
                let half = cosine.clamp(-1., 1.).acos();
                if dx < 0. { max_angle = max_angle.min(angle - half); }
                else { min_angle = min_angle.max(angle + half); }
            }
            if max_angle - min_angle >= font_size * 6.5 / radius {
                return Self { center, radius, min_angle: min_angle.to_degrees(), max_angle: max_angle.to_degrees(), font_size };
            }
            radius += 1.;
        }
    }
    /// Baseline X/Y and clockwise rotation in degrees, in reading order.
    pub fn glyphs(self, advances: &[f32]) -> Vec<[f32; 3]> {
        let mut cursor = -advances.iter().sum::<f32>() * 0.5;
        let min_angle = self.min_angle.to_radians() - cursor / self.radius;
        let max_angle = self.max_angle.to_radians() + cursor / self.radius;
        let center_angle = 80f32.to_radians().max(min_angle).min(max_angle);
        advances.iter().map(|advance| {
            let angle = center_angle - (cursor + advance * 0.5) / self.radius;
            cursor += advance;
            arc_baseline(self.center, self.radius, angle, -90.)
        }).collect()
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorReadoutMark {
    Glyph(char),
    Channel([f32; 3]),
}

pub struct ColorReadoutArc {
    pub font_size: f32,
    pub marks: Vec<(ColorReadoutMark, [f32; 3])>,
    reading_offsets: [usize; 4],
}

impl ColorReadoutArc {
    pub fn readings(&self) -> impl Iterator<Item = &[(ColorReadoutMark, [f32; 3])]> {
        self.reading_offsets.windows(2).map(|r| &self.marks[r[0]..r[1]])
    }
}

fn arc_baseline(center: [f32; 2], radius: f32, angle: f32, tangent: f32) -> [f32; 3] {
    let (sin, cos) = angle.sin_cos();
    [center[0] + radius * cos, center[1] + radius * sin, angle.to_degrees() + tangent]
}

impl ColorState {
    pub fn readout_arc(&self, half: f32, measure: impl FnMut(char, f32) -> f32) -> Option<ColorReadoutArc> {
        self.readout_arc_with_font(half, ColorArcCaption::font_size(half * 2.), measure)
    }
    pub fn readout_arc_with_font(&self, half: f32, initial_font: f32, mut measure: impl FnMut(char, f32) -> f32) -> Option<ColorReadoutArc> {
        if !half.is_finite() || half < 64. { return None; }
        let radius = ColorPanelLayout::channel_radius(half * 2.);
        let mut font = initial_font;
        let texts = self.readout_layout_text();
        let rgb = self.readout == ColorReadout::Rgb;
        let available = radius * std::f32::consts::FRAC_PI_2 - 4.;
        let (digit, widths, total) = loop {
            let digit = ('0'..='9').map(|c| measure(c, font)).fold(0., f32::max);
            let widths = texts.each_ref().map(|s| s.chars().map(|c| {
                if c.is_ascii_digit() || c == ' ' { digit } else { measure(c, font) }
            }).sum::<f32>() + if rgb { font * 0.8 + 2. } else { 0. });
            let total = widths.iter().sum::<f32>();
            if total + 6. <= available || font <= 8. { break (digit, widths, total); }
            font -= 0.25;
        };
        let gap = ((available - total) * 0.5).clamp(3., radius * 0.24);
        let mut cursor = -(total + gap * 2.) * 0.5;
        let mut marks = Vec::with_capacity(texts.iter().map(String::len).sum::<usize>() + 3);
        let mut reading_offsets = [0; 4];
        let anchor = |offset: f32| arc_baseline([half; 2], radius, -135f32.to_radians() + offset / radius, 90.);
        for (index, text) in texts.iter().enumerate() {
            let mut along = cursor;
            if rgb {
                let chip = font * 0.8;
                let ink = [[0.93, 0.31, 0.36], [0.25, 0.73, 0.43], [0.29, 0.56, 0.98]][index];
                marks.push((ColorReadoutMark::Channel(ink), anchor(along + chip * 0.5)));
                along += chip + 2.;
            }
            for c in text.chars() {
                let advance = if c.is_ascii_digit() || c == ' ' { digit } else { measure(c, font) };
                if c != ' ' { marks.push((ColorReadoutMark::Glyph(c), anchor(along + advance * 0.5))); }
                along += advance;
            }
            reading_offsets[index + 1] = marks.len();
            cursor += widths[index] + gap;
        }
        Some(ColorReadoutArc { font_size: font, marks, reading_offsets })
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct BareColorWheel {
    pub wheel: f32,
    pub stage: f32,
    pub inset: f32,
    pub height: f32,
    pub bottom: f32,
}
impl BareColorWheel {
    pub const MIN: f32=160.;
    pub const MAX: f32=232.;
    pub fn new(wheel: f32, hdr: bool) -> Option<Self> {
        if !wheel.is_finite() || !(Self::MIN..=Self::MAX).contains(&wheel) {return None;}
        let stage=ColorPanelLayout::stage_for_wheel(wheel)?;
        let inset=ColorPanelLayout::new(stage)?.wheel[1];
        let bottom=if hdr {let arc=HdrIntensityArc::new(stage)?;
            arc.center[1]+arc.radius+(arc.width*0.5).max(arc.marker_radius)+2.
        } else {inset+wheel};
        Some(Self {wheel,stage,inset,height:bottom-inset,bottom})
    }
    pub fn fit(width: f32, height: f32, hdr: bool) -> Option<Self> {
        if !width.is_finite() || !height.is_finite() || width<0. || height<0. {return None;}
        let (mut low,mut high)=(Self::MIN,width.clamp(Self::MIN,Self::MAX));
        if Self::new(high,hdr)?.height<=height {return Self::new(high,hdr);}
        while high-low>0.5 {let middle=(low+high)*0.5;
            if Self::new(middle,hdr)?.height<=height {low=middle;} else {high=middle;}
        }
        Self::new(low,hdr)
    }
}

impl ColorPanelLayout {
    pub fn height_for_width(width: f32, hdr: bool) -> crate::HeightRequest {
        let height = |stage| Self::fit(stage, None, 0., hdr).map(|fit| fit.natural_height.ceil());
        let minimum = height(128.).unwrap_or(128.);
        let natural = if width > 128. && width.is_finite() { height(width).unwrap_or(minimum) } else { minimum };
        crate::HeightRequest { minimum, natural }
    }
    pub fn fit(width: f32, height: Option<f32>, fixed_height: f32, hdr: bool) -> Option<ColorPanelFit> {
        Self::fit_minimum_scaled(width, height, fixed_height, hdr, 128., None)
    }
    pub fn fit_scaled(width: f32, height: Option<f32>, fixed_height: f32, hdr: bool, scale: Option<crate::DrawerScale>) -> Option<ColorPanelFit> {
        Self::fit_minimum_scaled(width, height, fixed_height, hdr, 128., scale)
    }
    pub fn fit_wheel(width: f32, height: f32, fixed_height: f32, hdr: bool, minimum_wheel: f32) -> Option<ColorPanelFit> {
        Self::fit_wheel_scaled(width, height, fixed_height, hdr, minimum_wheel, None)
    }
    pub fn fit_wheel_scaled(width: f32, height: f32, fixed_height: f32, hdr: bool, minimum_wheel: f32, scale: Option<crate::DrawerScale>) -> Option<ColorPanelFit> {
        Self::fit_minimum_scaled(width, Some(height), fixed_height, hdr, Self::stage_for_wheel(minimum_wheel)?.ceil(), scale)
    }
    fn fit_minimum_scaled(width: f32, height: Option<f32>, fixed_height: f32, hdr: bool, minimum: f32, scale: Option<crate::DrawerScale>) -> Option<ColorPanelFit> {
        if !width.is_finite() || width < 0. || !fixed_height.is_finite() || fixed_height < 0.
            || height.is_some_and(|h| !h.is_finite() || h < 0.) { return None; }
        let width = width.max(minimum);
        let geometry = |size| if hdr { Self::with_hdr_scaled(size, scale) } else { Self::new_scaled(size, scale) };
        let natural = geometry(width)?;
        let natural_height = natural.height().max(width);
        let room = height.map(|h| (h - fixed_height).max(0.));
        let (size, layout) = match room {
            Some(room) if natural_height > room => {
                if hdr {
                    let minimum_layout = Self::new(minimum)?;
                    let wheel = ColorWheelGeometry::new(1.)?;
                    let expansion = wheel.outer - wheel.disc_radius();
                    let rate = 0.5 + wheel.outer + expansion;
                    let offset = minimum_layout.readout_radius - minimum * wheel.outer
                        - 2. * minimum_layout.wheel[0] * expansion
                        + ColorArcCaption::font_size(minimum) + ColorArcCaption::BOTTOM;
                    let upper = ((room - offset) / rate).ceil().min(width.floor()).max(minimum) as u32;
                    match (minimum as u32..=upper).rev().find_map(|size| {
                        let layout = geometry(size as f32)?;
                        (layout.height().max(size as f32) <= room).then_some((size as f32, layout))
                    }) {
                        Some(fit) => fit,
                        None => (minimum, geometry(minimum)?),
                    }
                } else {
                    let upper = width.min(room).floor().max(minimum);
                    let candidate = geometry(upper)?;
                    if candidate.height().max(upper) <= room {
                        (upper, candidate)
                    } else {
                        match (minimum as u32..=upper as u32).rev().find_map(|size| {
                            let layout = geometry(size as f32)?;
                            (layout.height().max(size as f32) <= room).then_some((size as f32, layout))
                        }) {
                            Some(fit) => fit,
                            None => (minimum, geometry(minimum)?),
                        }
                    }
                }
            }
            _ => (width, natural),
        };
        Some(ColorPanelFit { size, height: layout.height().max(size), natural_height, layout })
    }
    pub fn stage_for_wheel(wheel: f32) -> Option<f32> {
        const MIN_WHEEL: f32 = 92.0;
        if !wheel.is_finite() || wheel < MIN_WHEEL { return None; }
        Some(if wheel >= 148.0 { wheel + 28.0 } else { (6.0 * wheel + 344.0) / 7.0 })
    }
    fn channel_radius(size: f32) -> f32 { (size - 28.) * 0.49 + 6. }
    pub fn wheel_inset(size: f32) -> f32 {
        14. + ((176. - size) / 12.).clamp(0., 4.)
    }
    pub fn wheel_diameter(stage: f32) -> f32 {
        (stage - 2.0 * Self::wheel_inset(stage)).max(0.0)
    }
    pub fn readout_hit_radius(width: f32) -> f32 {
        let size = width * 2.;
        if !size.is_finite() || size < 128. { 1. }
        else { (size - 2. * Self::wheel_inset(size)) * 0.49 + 2. }
    }
    pub fn readout_contains([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> bool {
        px >= x && py >= y && px <= x + w && py <= y + h
            && (px - x - w).hypot(py - y - h) >= Self::readout_hit_radius(w)
    }
    pub fn circle_contains([x, y, width, height]: [f32; 4], point: [f32; 2]) -> bool {
        [x, y, width, height, point[0], point[1]].into_iter().all(f32::is_finite)
            && width > 0. && height > 0.
            && (point[0] - x - width * 0.5).hypot(point[1] - y - height * 0.5)
                <= width.min(height) * 0.5
    }
    /// Preserve each swatch's SDR edge clearance from the new outer arc.
    pub fn with_hdr(size: f32) -> Option<Self> {
        Self::with_hdr_scaled(size, None)
    }
    pub fn with_hdr_scaled(size: f32, scale: Option<crate::DrawerScale>) -> Option<Self> {
        let mut layout = Self::new_scaled(size, scale)?;
        let wheel = ColorWheelGeometry::new(layout.wheel[2])?;
        let arc = HdrIntensityArc::new(size)?;
        let expansion = arc.radius + arc.width * 0.5 - wheel.outer;
        let old_background_y = layout.background[1];
        for b in [&mut layout.foreground, &mut layout.background, &mut layout.transparent] {
            let dx = b[0] + b[2] * 0.5 - arc.center[0];
            let dy = b[1] + b[3] * 0.5 - arc.center[1];
            let distance = dx.hypot(dy) + expansion;
            b[1] = arc.center[1] + (distance * distance - dx * dx).sqrt() - b[3] * 0.5;
        }
        layout.swap[1] += layout.background[1] - old_background_y;
        let font = if scale.is_some() { ColorArcCaption::drawer_font_size(size) } else { ColorArcCaption::font_size(size) };
        let radius = arc.radius + arc.width * 0.5 + font + layout.readout_radius - wheel.outer;
        layout.intensity_caption = ColorArcCaption::new(arc.center, radius, font,
            [layout.foreground, layout.background, layout.swap, layout.transparent]);
        Some(layout)
    }
    /// Include the swatches and the optional HDR caption.
    pub fn height(&self) -> f32 {
        [self.foreground, self.background, self.transparent, self.swap]
            .into_iter().map(|b| b[1] + b[3]).fold(0., f32::max)
            .max(self.intensity_caption.center[1] + self.intensity_caption.radius + ColorArcCaption::BOTTOM)
    }
    pub fn new(size: f32) -> Option<Self> {
        Self::new_scaled(size, None)
    }
    pub fn new_scaled(size: f32, scale: Option<crate::DrawerScale>) -> Option<Self> {
        if !size.is_finite() || size < 128. {
            return None;
        }
        let inset = Self::wheel_inset(size);
        let wheel = [inset, inset, size - 2. * inset, size - 2. * inset];
        let outer = wheel[2] * 0.49;
        let (fg, bg, swap, swap_gap, shape) = match scale {
            Some(scale) => {
                let k = scale.factor();
                let full_stage = Self::stage_for_wheel(scale.color_wheel_target()).unwrap_or(240. * k + 28.);
                let ratio = (size / full_stage).min(1.0);
                let max_fg = (44. * k).round();
                let fg = (44. * k * ratio).round().clamp(30., max_fg);
                let bg = (fg * (35. / 44.)).round();
                let max_swap = (24. * k).round();
                let swap = (24. * k * ratio).round().clamp(20., max_swap);
                let max_gap = (2. * k).round();
                let swap_gap = (2. * k * ratio).round().clamp(2., max_gap);
                let max_shape = (28. * k).round();
                let shape = (28. * k * ratio).round().clamp(24., max_shape);
                (fg, bg, swap, swap_gap, shape)
            }
            None => {
                let fg = (size * 0.17).round().clamp(30., 44.);
                let bg = (fg * 0.8).round();
                let swap = (size * 0.085).round().clamp(20., 24.);
                let shape = (size * 0.1).round().clamp(24., 28.);
                (fg, bg, swap, 2., shape)
            }
        };
        let background = [(fg * 0.54).round(), size - bg, bg, bg];
        let c = size * 0.5;
        let distance = (background[0] + bg * 0.5 - c).hypot(background[1] + bg * 0.5 - c);
        let transparent = (c + distance / std::f32::consts::SQRT_2 - bg * 0.5).round();
        let swap_x = background[0] + bg + swap_gap;
        let mut swap_y = size - swap;
        if scale.is_some() {
            let min_dist = outer + swap * 0.5;
            let dx = (swap_x + swap * 0.5 - c).abs();
            if dx < min_dist {
                let min_cy = c + (min_dist * min_dist - dx * dx).sqrt();
                swap_y = swap_y.max((min_cy - swap * 0.5).ceil());
            }
        }
        let angles = [-57_f32, -33.];
        Some(Self {
            wheel,
            foreground: [0., (size - fg - bg * 0.26).round(), fg, fg],
            background,
            transparent: [transparent, transparent, bg, bg],
            edit: [size - swap, 0., swap, swap],
            swap: [swap_x, swap_y, swap, swap],
            shapes: angles.map(|angle| {
                let r = outer + shape * 0.5 + 0.5;
                let a = angle.to_radians();
                [
                    (c + r * a.cos() - shape * 0.5).round(),
                    (c + r * a.sin() - shape * 0.5).round(),
                    shape,
                    shape,
                ]
            }),
            shape_rotations: angles.map(|a| a + 90.),
            readout: [0., 0., c.round(), c.round()],
            readout_radius: Self::channel_radius(size),
            intensity_caption: ColorArcCaption::default(),
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct ColorWheelGeometry {
    pub center: [f32; 2],
    pub outer: f32,
    pub inner: f32,
    pub disc_radius: f32,
    pub square: [f32; 3],
    /// White, black, pure hue. The triangle does not rotate with hue.
    pub triangle: [[f32; 2]; 3],
}
impl ColorWheelGeometry {
    pub const HUE_START_DEGREES: f32 = -150.;
    pub const MARKER_OUTLINE: f32 = 2.;
    pub fn new(size: f32) -> Option<Self> {
        if !size.is_finite() || size < 1. {
            return None;
        }
        let c = size * 0.5;
        let r = size * 0.38 * 0.94;
        let half = r / std::f32::consts::SQRT_2;
        Some(Self {
            center: [c; 2],
            outer: size * 0.49,
            inner: size * 0.38,
            // Give the round field more breathing room around its full rim.
            // Keep this in the shared geometry for raster, markers and hits.
            disc_radius: size * 0.38 * 0.86,
            square: [c - half, c - half, half * 2.],
            triangle: [
                [c - r * 0.5, c - r * 3_f32.sqrt() * 0.5],
                [c - r * 0.5, c + r * 3_f32.sqrt() * 0.5],
                [c + r, c],
            ],
        })
    }
    pub fn marker_radius(&self) -> f32 {
        (self.center[0] * 2. * 0.04).clamp(6., 10.)
    }
    pub fn compare_radius(&self) -> f32 {
        (self.center[0] * 2. * 0.12).min(24.).max(self.marker_radius() * 1.6)
    }
    pub fn compare_circle(&self, marker: [f32; 2], shares: CompareShares) -> ([f32; 2], f32) {
        let growth = self.compare_radius() - self.marker_radius();
        ([marker[0], marker[1] - growth * shares.finger], self.marker_radius() + growth * (shares.centered + shares.finger))
    }
    pub fn disc_radius(&self) -> f32 {
        self.disc_radius
    }
    pub fn square_components(&self, point: [f32; 2]) -> [f32; 2] {
        let [x, y, side] = self.square;
        [
            ((point[0] - x) / side).clamp(0., 1.),
            (1. - (point[1] - y) / side).clamp(0., 1.),
        ]
    }
    /// Smooth elliptical square-to-disc map. Full S/V range, including corners.
    /// https://arxiv.org/abs/1509.06344 (elliptical grid mapping)
    pub fn disc_marker(&self, [s, v]: [f32; 2]) -> [f32; 2] {
        let (a, b) = (2. * s - 1., 1. - 2. * v);
        [
            self.center[0] + self.disc_radius() * a * (1. - b * b * 0.5).sqrt(),
            self.center[1] + self.disc_radius() * b * (1. - a * a * 0.5).sqrt(),
        ]
    }
    pub const DISC_SNAP_DEGREES: f32 = 18.;
    pub fn disc_snap(&self, point: [f32; 2]) -> Option<[f32; 2]> {
        let (x, y) = (point[0] - self.center[0], point[1] - self.center[1]);
        if x.hypot(y) <= self.outer {
            return None;
        }
        let angle = y.atan2(x).to_degrees();
        [(-135., [0., 1.]), (-45., [1., 1.]), (90., [0.5, 0.])]
            .into_iter()
            .find(|(corner, _)| ((angle - corner + 540.).rem_euclid(360.) - 180.).abs() <= Self::DISC_SNAP_DEGREES)
            .map(|(_, sv)| sv)
    }
    /// The analytical inverse uses f64 to avoid cancellation near rim corners.
    /// Outside drags clamp to the rim without losing pointer capture.
    pub fn disc_components(&self, point: [f32; 2]) -> [f32; 2] {
        let mut x = (point[0] as f64 - self.center[0] as f64) / self.disc_radius() as f64;
        let mut y = (point[1] as f64 - self.center[1] as f64) / self.disc_radius() as f64;
        let radius_squared = x * x + y * y;
        if radius_squared > (1_f64 - 2e-7).powi(2) {
            let r = radius_squared.sqrt();
            x /= r;
            y /= r;
        }
        let t = x * x - y * y;
        let k = 2. * std::f64::consts::SQRT_2;
        let sqrt = |v: f64| v.max(0.).sqrt();
        let a = (sqrt(2. + t + k * x) - sqrt(2. + t - k * x)) * 0.5;
        let b = (sqrt(2. - t + k * y) - sqrt(2. - t - k * y)) * 0.5;
        [
            ((a + 1.) * 0.5).clamp(0., 1.) as f32,
            ((1. - b) * 0.5).clamp(0., 1.) as f32,
        ]
    }
    pub fn hue_at(&self, point: [f32; 2]) -> f32 {
        ((point[1] - self.center[1])
            .atan2(point[0] - self.center[0])
            .to_degrees()
            - Self::HUE_START_DEGREES)
            .rem_euclid(360.)
    }
    pub fn hit_shape(&self, point: [f32; 2], shape: ColorShape) -> Option<ColorWheelPart> {
        if !point.into_iter().all(f32::is_finite) {
            return None;
        }
        if shape != ColorShape::Circle {
            return self.hit(
                point,
                if shape == ColorShape::Square {
                    ColorSpace::Hsv
                } else {
                    ColorSpace::Hls
                },
            );
        }
        let r = (point[0] - self.center[0]).hypot(point[1] - self.center[1]);
        if (self.inner..=self.outer).contains(&r) {
            Some(ColorWheelPart::Hue)
        } else if r <= self.disc_radius() {
            Some(ColorWheelPart::Field)
        } else {
            None
        }
    }
    pub fn hue_marker(&self, hue: f32) -> [f32; 2] {
        let angle = (hue + Self::HUE_START_DEGREES).to_radians();
        let r = (self.outer + self.inner) * 0.5;
        [
            self.center[0] + r * angle.cos(),
            self.center[1] + r * angle.sin(),
        ]
    }
    pub fn hit(&self, point: [f32; 2], space: ColorSpace) -> Option<ColorWheelPart> {
        if !point.into_iter().all(f32::is_finite) {
            return None;
        }
        let radius = (point[0] - self.center[0]).hypot(point[1] - self.center[1]);
        if (self.inner..=self.outer).contains(&radius) {
            return Some(ColorWheelPart::Hue);
        }
        let inside = match space {
            ColorSpace::Hsv => {
                let [x, y, side] = self.square;
                (x..=x + side).contains(&point[0]) && (y..=y + side).contains(&point[1])
            }
            ColorSpace::Hls => barycentric(self.triangle, point)
                .into_iter()
                .all(|v| v >= -1e-5),
        };
        inside.then_some(ColorWheelPart::Field)
    }
}
fn barycentric([a, b, c]: [[f32; 2]; 3], p: [f32; 2]) -> [f32; 3] {
    let cross = |u: [f32; 2], v: [f32; 2]| u[0] * v[1] - u[1] * v[0];
    let sub = |u: [f32; 2], v: [f32; 2]| [u[0] - v[0], u[1] - v[1]];
    let area = cross(sub(b, a), sub(c, a));
    let w = cross(sub(b, p), sub(c, p)) / area;
    let k = cross(sub(c, p), sub(a, p)) / area;
    [w, k, 1. - w - k]
}
fn triangle_weights(triangle: [[f32; 2]; 3], p: [f32; 2]) -> [f32; 3] {
    let weights = barycentric(triangle, p);
    if weights.into_iter().all(|v| v >= 0.) {
        return weights;
    }
    let mut closest = triangle[0];
    let mut distance = f32::INFINITY;
    for i in 0..3 {
        let a = triangle[i];
        let b = triangle[(i + 1) % 3];
        let d = [b[0] - a[0], b[1] - a[1]];
        let t = (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / (d[0] * d[0] + d[1] * d[1]))
            .clamp(0., 1.);
        let q = [a[0] + t * d[0], a[1] + t * d[1]];
        let squared = (q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2);
        if squared < distance {
            closest = q;
            distance = squared;
        }
    }
    // Roundoff at corners must not leak values outside the sRGB range.
    let weights = barycentric(triangle, closest).map(|v| v.clamp(0., 1.));
    let total: f32 = weights.iter().sum();
    weights.map(|v| v / total)
}

#[cfg(test)]
mod tests {
    #[test]
    fn readout_gamut_checks_display_and_document_without_clipping_paint() {
        let mut colors=ColorState::default();
        let red=RgbColor::new(RgbSpace::DisplayP3,[1.,0.,0.,1.]).unwrap();
        colors.set_color(red).unwrap();
        assert!(colors.view().out_of_gamut);
        assert!(colors.readout_out_of_gamut(RgbSpace::DisplayP3,false));
        colors.set_rgb_space(RgbSpace::DisplayP3).unwrap();
        assert!(!colors.readout_out_of_gamut(RgbSpace::DisplayP3,false));
        assert_eq!(colors.definition(),red);
        colors.set_rgb_space(RgbSpace::Srgb).unwrap();
        colors.set_document_depth(layer_core::color::SampleDepth::F32).unwrap();
        colors.set_color(RgbColor::from_linear(RgbSpace::Srgb,[8.,2.,1.,1.]).unwrap()).unwrap();
        assert!(colors.view().out_of_gamut);
        let view=colors.view_mapped(Default::default(),&crate::Localizer::shared(crate::UiLanguage::English));
        assert!(!view.out_of_gamut);
        assert_eq!(view.intensity_range,HdrIntensityArc::range(colors.hdr_intensity(),colors.hdr_depth));
        colors.set_color(red).unwrap();
        assert!(colors.readout_out_of_gamut(RgbSpace::Srgb,true));
    }
    #[test]
    fn bare_wheel_fits_its_allocation_and_retains_the_scroll_minimum() {
        for hdr in [false,true] {for width in [120.,160.,188.,232.,400.] {for height in [120.,180.,232.,400.] {
            let fit=BareColorWheel::fit(width,height,hdr).unwrap();
            assert!((BareColorWheel::MIN..=BareColorWheel::MAX).contains(&fit.wheel));
            if width>=BareColorWheel::MIN {assert!(fit.wheel<=width);}
            if BareColorWheel::new(BareColorWheel::MIN,hdr).unwrap().height<=height {assert!(fit.height<=height+0.001);}
            assert!((ColorPanelLayout::new(fit.stage).unwrap().wheel[2]-fit.wheel).abs()<0.001);
            assert!((fit.inset+fit.height-fit.bottom).abs()<0.001);
        }}}
        for [width,height] in [[f32::NAN,200.],[200.,f32::INFINITY],[-1.,200.],[200.,-1.]] {
            assert!(BareColorWheel::fit(width,height,false).is_none());
        }
    }
    #[test]
    fn swatch_stacking_follows_the_remembered_paint() {
        let mut colors = ColorState::default();
        let check = |colors: &ColorState, front| {
            let view = colors.view();
            assert_eq!(colors.front_swatch(), front);
            assert_eq!(view.front_swatch, front);
            assert_eq!(view.swatches.each_ref().map(|s| s.slot),
                [ColorSlot::Foreground, ColorSlot::Background, ColorSlot::Transparent]);
            assert_eq!(serde_json::to_value(&view).unwrap()["front_swatch"],
                serde_json::to_value(front).unwrap());
        };
        check(&colors, ColorSlot::Foreground);
        for slot in [ColorSlot::Background, ColorSlot::Foreground] {
            colors.apply_canonical(ColorAction::Select { slot }).unwrap();
            check(&colors, slot);
            colors.apply_canonical(ColorAction::Swap).unwrap();
            check(&colors, slot);
            colors.apply_canonical(ColorAction::ToggleTransparent).unwrap();
            check(&colors, slot);
            colors.apply_canonical(ColorAction::ToggleTransparent).unwrap();
            check(&colors, slot);
            colors.apply_canonical(ColorAction::Select { slot: ColorSlot::Transparent }).unwrap();
            check(&colors, slot);
            colors.apply_canonical(ColorAction::QuickColor { white: true }).unwrap();
            assert_eq!(colors.slot, ColorSlot::Temporary);
            check(&colors, ColorSlot::Foreground);
        }
    }

    #[test]
    fn swatch_hit_regions_include_the_visible_rim() {
        for inset in [0., 1., 3.] {
            let bounds = [-inset, -inset, 38., 38.];
            let center = 19. - inset;
            for angle in 0..360 {
                let angle = (angle as f32).to_radians();
                for (radius, inside) in [(18.5, true), (19.5, false)] {
                    assert_eq!(ColorPanelLayout::circle_contains(bounds,
                        [center + radius * angle.cos(), center + radius * angle.sin()]), inside);
                }
            }
            assert!(!ColorPanelLayout::circle_contains(bounds, [-inset, -inset]));
            assert!(!ColorPanelLayout::circle_contains(bounds, [f32::NAN, center]));
        }
        assert!(!ColorPanelLayout::circle_contains([0.; 4], [0.; 2]));
    }

    #[test]
    fn active_color_projection_localizes_labels_without_changing_numeric_geometry() {
        let en = crate::Localizer::shared(crate::UiLanguage::English);
        let ja = crate::Localizer::shared(crate::UiLanguage::Japanese);
        let colors = super::ColorState::default();
        let english = colors.view_in_localized(layer_core::color::RgbSpace::Srgb, &en);
        let japanese = colors.view_in_localized(layer_core::color::RgbSpace::Srgb, &ja);
        assert_eq!(english.readout_layout_text, japanese.readout_layout_text);
        assert_eq!(english.readout_label, japanese.readout_label);
        assert_eq!(english.wheel_marker, japanese.wheel_marker);
        assert_eq!(english.marker_color, japanese.marker_color);
        assert_eq!(japanese.components[0].name, ja.text(crate::MessageId::COLOR_FORM_FIELD_HUE));
        assert_eq!(japanese.swatches[0].label, ja.text(crate::MessageId::COMMANDS_FOREGROUND_COLOR));
        assert!(japanese.readout_description.contains(ja.text(crate::MessageId::COLOR_FORM_FIELD_CHROMA).as_ref()));
        assert!(japanese.readout_description.ends_with(ja.text(crate::MessageId::NATIVE_COLOR_SWITCH_READOUT).as_ref()));
        assert_ne!(english.readout_description, japanese.readout_description);
        for value in colors.readout_text() { assert!(japanese.readout_description.contains(&value)); }
    }
    use super::*;
    fn component(state: &mut ColorState, index: usize, value: f32) {
        let mut values = state.components();
        values[index] = value;
        state.set_components(values).unwrap();
    }
    fn alpha(state: &mut ColorState, value: f32) {
        let mut color = state.definition();
        color.rgba[3] = value;
        state.apply(ColorAction::Definition { color }).unwrap();
    }
    #[test]
    fn circle_rotates_its_guide_and_hits_together_and_reports_oklch() {
        let g = ColorWheelGeometry::new(236.).unwrap();
        let mut state = ColorState::default();
        for rgb in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] {
            state.set_rgba([rgb[0], rgb[1], rgb[2], 1.]).unwrap();
            assert_eq!(state.readout_label(), "OKLCH");
            assert!((state.readout_values()[2] - state.wheel_components()[0]).abs() < 0.001);
            let model = state.view();
            assert_eq!(model.wheel_hue_start_degrees, -174.);
            let ok_angle = state.wheel_components()[0] + state.wheel_hue_start_degrees();
            let hsv_angle = state.components()[0] + ColorWheelGeometry::HUE_START_DEGREES;
            assert!((ok_angle - hsv_angle).abs() < 7.);
        }
        let blue = state.wheel_hue_marker(&g, state.wheel_components()[0]);
        assert!((blue[0] - g.center[0]).abs() < 0.2 && blue[1] > g.center[1]);
        for hue in (0..360).step_by(3) {
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Hue,
                    point: state.wheel_hue_marker(&g, hue as f32),
                    size: 236.,
                })
                .unwrap();
            let delta = (state.wheel_components()[0] - hue as f32 + 180.).rem_euclid(360.) - 180.;
            assert!(delta.abs() < 0.001);
        }
        state.set_okhsv([137., 0., 70.]).unwrap();
        let gray = state.rgba();
        let readout = state.readout_values();
        state.set_okhsv([29.23, 0., 70.]).unwrap();
        assert_eq!(state.rgba(), gray);
        assert_ne!(state.readout_values()[2], readout[2]);
        state.validate().unwrap();
    }
    fn digit_cells(state: &ColorState) -> [String; 3] {
        state.readout_layout_text().map(|text| text.chars()
            .map(|c| if c.is_ascii_digit() || c == ' ' { '#' } else { c }).collect())
    }
    #[test]
    fn readout_reserves_fixed_digit_cells_and_keeps_accessible_text_unpadded() {
        let mut state = ColorState::default();
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Square,
            })
            .unwrap();
        for values in [[9., 9., 9.], [10., 10., 10.], [100., 100., 100.]] {
            state
                .set_rgba(from_components(values, ColorSpace::Hsv, 1.))
                .unwrap();
            let cells = digit_cells(&state);
            assert_eq!(cells, ["###°", "###%", "###%"]);
            assert!(state.readout_text().iter().all(|s| !s.starts_with(' ')));
        }
    }
    #[test]
    fn oklch_readout_keeps_fixed_cells_and_chroma_precision() {
        let mut state = ColorState::default();
        for rgb in [
            [0.; 3],
            [1.; 3],
            [1., 0., 0.],
            [0., 0., 1.],
            [0.2, 0.72, 0.58],
        ] {
            state.set_rgba([rgb[0], rgb[1], rgb[2], 1.]).unwrap();
            let cells = digit_cells(&state);
            assert_eq!(cells, ["###%", "#.###", "###°"]);
            assert!(state.readout_text().iter().all(|s| !s.starts_with(' ')));
        }
        state.set_rgba([1., 0., 0., 1.]).unwrap();
        assert_eq!(state.readout_text(), ["63%", "0.258", "29°"]);
        assert!(state.readout_description().contains("Chroma 0.258"));
        for value in [0., 70., 100.] {
            state.set_okhsv([9., 0., value]).unwrap();
            state.set_okhsv([100., 0., value]).unwrap();
            assert_eq!(state.readout_text()[2], "100°");
            assert_eq!(state.readout_text()[1], "0.000");
        }
    }
    #[test]
    fn powerless_coordinates_survive_picking_hue_alpha_slots_and_persistence() {
        for shape in [ColorShape::Circle, ColorShape::Square] {
            let mut state = ColorState::default();
            state.apply(ColorAction::Shape { shape }).unwrap();
            let g = ColorWheelGeometry::new(236.).unwrap();
            for saturation in [0.15, 0.85, 0.4] {
                let point = if shape == ColorShape::Circle {
                    g.disc_marker([saturation, 0.])
                } else {
                    [
                        g.square[0] + saturation * g.square[2],
                        g.square[1] + g.square[2],
                    ]
                };
                state
                    .apply(ColorAction::PickWheel {
                        part: ColorWheelPart::Field,
                        point,
                        size: 236.,
                    })
                    .unwrap();
                assert!(state.rgba()[..3].iter().all(|v| *v < 1e-6));
                assert!((state.wheel_components()[1] - saturation * 100.).abs() < 0.001);
                let marker = state.wheel_marker(&g);
                assert!((point[0] - marker[0]).hypot(point[1] - marker[1]) < 0.001);
                state
                    .apply(ColorAction::PickWheel {
                        part: ColorWheelPart::Hue,
                        point: state.wheel_hue_marker(&g, 237.),
                        size: 236.,
                    })
                    .unwrap();
                alpha(&mut state, 0.4);
                assert!((state.wheel_components()[1] - saturation * 100.).abs() < 0.001);
                assert!((state.wheel_components()[0] - 237.).abs() < 0.001);
                state.validate().unwrap();
            }
            let before = state.wheel_components();
            state = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
            state
                .apply(ColorAction::Select {
                    slot: ColorSlot::Background,
                })
                .unwrap();
            component(&mut state, 0, 120.);
            state.apply(ColorAction::Swap).unwrap();
            assert_eq!(state.wheel_components(), before);
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Field,
                    point: if shape == ColorShape::Circle {
                        g.disc_marker([0.4, 0.75])
                    } else {
                        [
                            g.square[0] + g.square[2] * 0.4,
                            g.square[1] + g.square[2] * 0.25,
                        ]
                    },
                    size: 236.,
                })
                .unwrap();
            assert!((state.wheel_components()[1] - 40.).abs() < 0.001);
            let expected = if shape == ColorShape::Circle {
                let [r, g, b] = okhsv::to_rgb_in(RgbSpace::Srgb, [237., 40., 75.]);
                [r, g, b, 0.4]
            } else {
                from_components([237., 40., 75.], ColorSpace::Hsv, 0.4)
            };
            for (a, b) in state.rgba().into_iter().zip(expected) {
                assert!((a - b).abs() < 1e-6);
            }
        }
    }
    #[test]
    fn hls_readout_and_powerless_saturation_follow_triangle() {
        let mut state = ColorState::default();
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Triangle,
            })
            .unwrap();
        for lightness in [0., 100.] {
            for (index, value) in [(0, 275.), (1, lightness), (2, 73.)] {
                component(&mut state, index, value);
            }
            assert_eq!(state.readout_label(), "HLS");
            assert_eq!(state.readout_values(), [275., lightness, 73.]);
            assert!(state.readout_description().contains("Lightness"));
            state.validate().unwrap();
            component(&mut state, 1, 50.);
            assert_eq!(state.components(), [275., 50., 73.]);
        }
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Circle,
            })
            .unwrap();
        assert_eq!(state.readout_label(), "OKLCH");
        // Public color replacements must never expose stale coordinates.
        state.foreground = RgbColor::new(RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
        assert_eq!(state.components(), [0., 100., 100.]);
        state.validate().unwrap();
    }
    #[test]
    fn saved_coordinates_are_validated() {
        let mut state = ColorState::default();
        component(&mut state, 1, 80.);
        let mut json = serde_json::to_value(&state).unwrap();
        json["coordinates"][0]["hsv"][1] = 101.into();
        assert!(
            serde_json::from_value::<ColorState>(json.clone())
                .unwrap()
                .validate()
                .is_err()
        );
        json["coordinates"][0]["hsv"][1] = 0.into();
        assert!(
            serde_json::from_value::<ColorState>(json)
                .unwrap()
                .validate()
                .is_err()
        );
    }
    #[test]
    fn color_fit_uses_the_largest_fitting_stage_across_disconnected_hdr_ranges() {
        for width in [280., 400., 800.] {
            let fit = ColorPanelLayout::fit(width, Some(200.), 16., true).unwrap();
            assert_eq!(fit.size, 159.);
            assert!(fit.height <= 184.);
            for size in 160..=width as u32 {
                assert!(ColorPanelLayout::with_hdr(size as f32).unwrap().height() > 184., "{size}");
            }
            assert!(ColorPanelLayout::with_hdr(151.).unwrap().height() > 184.);
            assert!(ColorPanelLayout::with_hdr(157.).unwrap().height() < 184.);
        }
        let fit = ColorPanelLayout::fit(4352., Some(145.), 16., false).unwrap();
        assert_eq!((fit.size, fit.height), (129., 129.));
    }

    #[test]
    fn color_fit_preserves_width_only_natural_height_and_fractional_unconstrained_size() {
        for hdr in [false, true] {
            let natural = ColorPanelLayout::fit(280.5, None, 16., hdr).unwrap();
            assert_eq!(natural.size, 280.5);
            assert_eq!(natural.height, natural.natural_height);
            for (height, fixed) in [(1000., 16.), (200., 0.), (200., 16.), (0., 16.)] {
                let fit = ColorPanelLayout::fit(280.5, Some(height), fixed, hdr).unwrap();
                assert_eq!(fit.natural_height, natural.natural_height);
                assert!(fit.size >= 128. && fit.size <= 280.5);
                if height == 1000. { assert_eq!(fit.size, natural.size); }
                if height == 0. { assert_eq!(fit.size, 128.); }
            }
        }
        for (width, height, fixed) in [(f32::NAN, None, 0.), (280., Some(f32::INFINITY), 0.),
            (-1., None, 0.), (280., Some(-1.), 0.), (280., None, -1.)] {
            assert!(ColorPanelLayout::fit(width, height, fixed, true).is_none());
        }
    }

    #[test]
    fn color_fit_hdr_scan_matches_exhaustive_maximum() {
        for room in [140., 170., 183.5, 184., 200., 237., 300., 500., 1000., 2000.] {
            let width = 2400.;
            let fit = ColorPanelLayout::fit(width, Some(room + 16.), 16., true).unwrap();
            let expected = (128..=width as u32).rev().find(|&size|
                ColorPanelLayout::with_hdr(size as f32).unwrap().height().max(size as f32) <= room).unwrap_or(128);
            assert_eq!(fit.size, expected as f32, "{room}");
        }
    }

    #[test]
    fn curved_controls_fit_four_tiles_without_covering_the_hue_ring() {
        for size in 128..=600 {
            let l = ColorPanelLayout::new(size as f32).unwrap();
            let c = size as f32 * 0.5;
            let outer = l.wheel[2] * 0.49;
            for b in [
                l.foreground,
                l.background,
                l.transparent,
                l.swap,
                l.shapes[0],
                l.shapes[1],
            ] {
                assert!(
                    b[0] >= 0.
                        && b[1] >= 0.
                        && b[0] + b[2] <= size as f32
                        && b[1] + b[3] <= l.height(),
                    "{size}: {b:?}"
                );
                let d = (b[0] + b[2] * 0.5 - c).hypot(b[1] + b[3] * 0.5 - c);
                assert!(d - b[2] * 0.5 >= outer - 0.5, "{size}: {b:?} covers ring");
            }
            let [a, b] = l.shapes;
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) >= a[2] - 0.5);
            assert_eq!(l.background[2], l.transparent[2]);
            assert!(l.foreground[2] > l.background[2]);
        }
    }

    #[test]
    fn hdr_caption_follows_the_lower_edge_and_clears_swap_at_every_panel_width() {
        for size in 128..=600 {
            let layout = ColorPanelLayout::with_hdr(size as f32).unwrap();
            let arc = HdrIntensityArc::new(size as f32).unwrap();
            let wheel = ColorWheelGeometry::new(layout.wheel[2]).unwrap();
            let caption = layout.intensity_caption;
            let outer = arc.radius + arc.width * 0.5;
            assert_eq!(caption.font_size, (size as f32 * 0.044).clamp(9., 12.));
            assert!(caption.radius - caption.font_size - outer
                >= layout.readout_radius - wheel.outer - 1e-4);
            for text in ["+0.00 EV", "-2.00 EV", "+16.00 EV", "-149.00 EV"] {
                let advances: Vec<_> = text.chars().map(|c|
                    caption.font_size * if c == '.' { 0.28 } else { 0.65 }).collect();
                let glyphs = caption.glyphs(&advances);
                assert!(glyphs.windows(2).all(|pair| pair[0][0] < pair[1][0] && pair[0][2] > pair[1][2]));
                for ([x, y, rotation], advance) in glyphs.into_iter().zip(advances) {
                    assert!(((x - caption.center[0]).hypot(y - caption.center[1]) - caption.radius).abs() < 1e-4);
                    assert!((rotation - ((y - caption.center[1]).atan2(x - caption.center[0]).to_degrees() - 90.)).abs() < 1e-4);
                    let angle = rotation.to_radians();
                    for dx in [-advance * 0.5, advance * 0.5] {
                        for dy in [-caption.font_size, 3.] {
                            let p = [x + dx * angle.cos() - dy * angle.sin(), y + dx * angle.sin() + dy * angle.cos()];
                            for control in [layout.foreground, layout.background, layout.swap, layout.transparent] {
                                assert!((p[0] - control[0] - control[2] * 0.5).hypot(p[1] - control[1] - control[3] * 0.5)
                                    >= control[2] * 0.5 + 3., "{size} {text}: {p:?} crowds {control:?}");
                            }
                            assert!(p[0] <= size as f32 && p[1] <= layout.height(), "{size} {text}: {p:?}");
                            assert!((p[0] - arc.center[0]).hypot(p[1] - arc.center[1]) >= outer + 3.,
                                "{size} {text}: {p:?} covers the intensity arc");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn transparency_mirrors_the_background_swatch_across_the_wheel_diagonal() {
        for size in 128..=600 {
            let l = ColorPanelLayout::new(size as f32).unwrap();
            let c = size as f32 * 0.5;
            let center = |b: [f32; 4]| (b[0] + b[2] * 0.5 - c).hypot(b[1] + b[3] * 0.5 - c);
            assert_eq!(l.transparent[0], l.transparent[1], "{size}");
            assert!((center(l.transparent) - center(l.background)).abs() <= 0.75, "{size}");
            assert_eq!(l.height(), size as f32);
        }
    }

    #[test]
    fn the_comparison_stays_on_the_marker_and_keeps_a_fingers_bottom_edge() {
        for size in [114., 122., 128., 240., 300.] {
            let g = ColorWheelGeometry::new(size).unwrap();
            let (small, large) = (g.marker_radius(), g.compare_radius());
            assert_eq!(large, (size * 0.12).min(24.));
            let corner = [g.square[0] + g.square[2], g.square[1]];
            for marker in [g.center, g.disc_marker([1., 1.]), g.disc_marker([0.5, 1.]), g.disc_marker([1., 0.25]), corner] {
                assert_eq!(g.compare_circle(marker, CompareShares::default()), (marker, small), "{size}: the marker rests where it is");
                for share in [-0.25, 0.3, 1., 1.25] {
                    let grown = small + (large - small) * share;
                    assert_eq!(g.compare_circle(marker, CompareShares { centered: share, ..CompareShares::default() }), (marker, grown), "{size}: a pen or mouse circle stays on the marker");
                    let (at, radius) = g.compare_circle(marker, CompareShares { finger: share, ..CompareShares::default() });
                    assert!(at[0] == marker[0] && radius == grown && (at[1] + radius - marker[1] - small).abs() < 1e-3, "{size} {share}: a finger's circle keeps its bottom edge one marker radius below the pick");
                }
            }
        }
    }

    #[test]
    fn circle_drags_past_the_hue_ring_snap_to_white_full_color_and_black() {
        let g = ColorWheelGeometry::new(200.).unwrap();
        let rim = |degrees: f32, radius: f32| {
            let a = degrees.to_radians();
            [g.center[0] + radius * a.cos(), g.center[1] + radius * a.sin()]
        };
        let beyond = g.outer + 4.;
        for (degrees, expected) in [(-135., [0., 1.]), (-45., [1., 1.]), (90., [0.5, 0.])] {
            for offset in [-ColorWheelGeometry::DISC_SNAP_DEGREES + 0.1, 0., ColorWheelGeometry::DISC_SNAP_DEGREES - 0.1] {
                assert_eq!(g.disc_snap(rim(degrees + offset, beyond)), Some(expected), "{degrees} {offset}");
            }
            assert_eq!(g.disc_snap(rim(degrees + ColorWheelGeometry::DISC_SNAP_DEGREES + 0.5, beyond)), None);
            assert_eq!(g.disc_snap(rim(degrees, g.outer - 1.)), None);
        }
        let mut state = ColorState::default();
        state.apply_canonical(ColorAction::Shape { shape: ColorShape::Circle }).unwrap();
        state.apply_canonical(ColorAction::PickWheel { part: ColorWheelPart::Field, point: rim(-133., beyond), size: 200. }).unwrap();
        assert_eq!(ColorLibrary::hex_preview(state.definition()), "#FFFFFF");
        let hue = state.okhsv_components()[0];
        state.apply_canonical(ColorAction::PickWheel { part: ColorWheelPart::Field, point: rim(-47., beyond), size: 200. }).unwrap();
        assert_eq!(state.okhsv_components()[1..], [100., 100.]);
        assert_eq!(state.okhsv_components()[0], hue);
        state.apply_canonical(ColorAction::PickWheel { part: ColorWheelPart::Field, point: rim(-120., beyond), size: 200. }).unwrap();
        assert_ne!(state.okhsv_components()[1..], [100., 100.]);
        state.apply_canonical(ColorAction::PickWheel { part: ColorWheelPart::Field, point: rim(95., beyond), size: 200. }).unwrap();
        assert_eq!(state.definition().encoded_in(RgbSpace::Srgb).unwrap()[..3], [0., 0., 0.]);
    }
    #[test]
    fn disc_projection_is_reversible_at_edges_center_and_interior() {
        for size in [1., 100., 236., 472.] {
            let g = ColorWheelGeometry::new(size).unwrap();
            for si in 0..=40 {
                for vi in 0..=40 {
                    let sv = [si as f32 / 40., vi as f32 / 40.];
                    let p = g.disc_marker(sv);
                    let actual = g.disc_components(p);
                    assert!(
                        (sv[0] - actual[0]).abs() < 2e-6 && (sv[1] - actual[1]).abs() < 2e-6,
                        "{sv:?} -> {actual:?}"
                    );
                }
            }
            let mut state = ColorState::default();
            state.set_rgba([0.2, 0.72, 0.58, 0.4]).unwrap();
            let before = state.rgba();
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Field,
                    point: state.wheel_marker(&g),
                    size,
                })
                .unwrap();
            for (a, b) in state.rgba().into_iter().zip(before) {
                assert!((a - b).abs() < 1e-6);
            }
            for p in [[-size, -size], [2. * size, 2. * size], [size * 0.5, -size]] {
                let sv = g.disc_components(p);
                assert!(sv.into_iter().all(|c| (0.0..=1.0).contains(&c)));
                assert_eq!(g.hit_shape(p, ColorShape::Circle), None);
                state
                    .apply(ColorAction::PickWheel {
                        part: ColorWheelPart::Field,
                        point: p,
                        size,
                    })
                    .unwrap();
                state.validate().unwrap();
                assert_eq!(state.rgba()[3], 0.4);
            }
        }
    }
    #[test]
    fn readout_and_shape_cycles_preserve_paint_and_survive_serialization() {
        let mut state = ColorState::default();
        assert_eq!(state.shape, ColorShape::Circle);
        assert_eq!(state.readout, ColorReadout::Shape);
        state.set_rgba([0.2, 0.72, 0.58, 0.4]).unwrap();
        let paint = state.rgba();
        for shape in [ColorShape::Square, ColorShape::Triangle, ColorShape::Circle] {
            state.readout = ColorReadout::Rgb;
            state.apply(ColorAction::Shape { shape }).unwrap();
            assert_eq!(state.shape, shape);
            assert_eq!(state.readout, ColorReadout::Shape);
            assert!(state.readout_description().ends_with("Switch to RGB"));
            for model in [ColorReadout::Rgb, ColorReadout::Shape] {
                state.apply(ColorAction::ToggleReadout).unwrap();
                assert_eq!(state.readout, model);
                assert_eq!(state.rgba(), paint);
                let saved = serde_json::to_string(&state).unwrap();
                assert_eq!(serde_json::from_str::<ColorState>(&saved).unwrap(), state);
            }
        }
        let before = state.clone();
        assert!(
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Field,
                    point: [f32::NAN, 0.],
                    size: 100.
                })
                .is_err()
        );
        assert_eq!(state, before);
    }
    #[test]
    fn okhsv_circle_keeps_color_when_switching_models() {
        for rgb in [
            [0., 0., 0.],
            [1., 1., 1.],
            [0.5; 3],
            [1., 0., 0.],
            [0., 0., 1.],
            [0.2, 0.72, 0.58],
            [0.01, 0.02, 0.04],
        ] {
            let mut state = ColorState::default();
            state.set_rgba([rgb[0], rgb[1], rgb[2], 0.35]).unwrap();
            let original = state.rgba();
            let circle = state.wheel_components();
            for shape in [ColorShape::Square, ColorShape::Triangle, ColorShape::Circle] {
                state.apply(ColorAction::Shape { shape }).unwrap();
                assert_eq!(state.rgba(), original);
                if shape != ColorShape::Circle {
                    assert_eq!(state.wheel_components(), state.components());
                }
            }
            assert_eq!(state.wheel_components(), circle);
        }
        // Okhsv has its own hue angles. Legacy host payloads remain ordinary HSV.
        let mut red = ColorState::default();
        red.set_rgba([1., 0., 0., 1.]).unwrap();
        assert_eq!(red.view().components[0].value, 0.);
        assert!((red.view().wheel_components[0] - 29.23).abs() < 0.01);
        assert!(red.wheel_hue_stops().len() >= 361);
        assert_eq!(red.readout_label(), "OKLCH");
    }
    #[test]
    fn okhsv_memory_is_validated_and_keeps_gray_hue_and_black_saturation() {
        let mut state = ColorState::default();
        state.set_okhsv([263.5, 84., 0.]).unwrap();
        let black_marker = state.wheel_marker(&ColorWheelGeometry::new(236.).unwrap());
        alpha(&mut state, 0.2);
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Square,
            })
            .unwrap();
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Circle,
            })
            .unwrap();
        assert_eq!(
            state.wheel_marker(&ColorWheelGeometry::new(236.).unwrap()),
            black_marker
        );
        state.set_okhsv([137., 0., 70.]).unwrap();
        state.set_rgba([0.5, 0.5, 0.5, 0.2]).unwrap();
        assert_eq!(state.wheel_components()[0], 137.);
        state.validate().unwrap();
        for invalid in [
            [361., 0., 70.],
            [137., 101., 70.],
            [137., 0., 101.],
            [137., 95., 70.],
        ] {
            let mut saved = serde_json::to_value(&state).unwrap();
            saved["coordinates"][0]["okhsv"] = serde_json::json!(invalid);
            assert!(
                serde_json::from_value::<ColorState>(saved)
                    .unwrap()
                    .validate()
                    .is_err()
            );
        }
    }
    #[test]
    fn oklch_readout_matches_reference_primaries_and_retains_neutral_hue() {
        // Oklab reference primaries, in cylindrical coordinates.
        // https://bottosson.github.io/posts/oklab/#table-of-example-colors
        for (rgb, expected) in [
            ([0., 0., 0.], [0., 0., 137.]),
            ([1., 1., 1.], [100., 0., 137.]),
            ([1., 0., 0.], [62.795536, 0.2576833, 29.233885]),
            ([0., 1., 0.], [86.64396, 0.2948272, 142.49534]),
            ([0., 0., 1.], [45.20137, 0.3132144, 264.05203]),
        ] {
            let mut state = ColorState::default();
            state.set_okhsv([137., 50., 70.]).unwrap();
            state.set_rgba([rgb[0], rgb[1], rgb[2], 1.]).unwrap();
            state.readout = ColorReadout::Shape;
            for (a, b) in state.readout_values().into_iter().zip(expected) {
                assert!((a - b).abs() < 0.0001, "{rgb:?}: {a} != {b}");
            }
            state
                .apply(ColorAction::Select {
                    slot: ColorSlot::Transparent,
                })
                .unwrap();
            for (a, b) in state.readout_values().into_iter().zip(expected) {
                assert!((a - b).abs() < 0.0001);
            }
        }
    }
    #[test]
    fn hue_guides_keep_shape_orientation() {
        let side = 101;
        let mut bytes = vec![0; side * side * 4];
        for space in RgbSpace::ALL {
            for shape in [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle] {
                assert!(render_hue_guide_in(side as u32, shape, space, RgbSpace::Srgb, &mut bytes));
                let mut state = ColorState::default();
                state.set_rgb_space(space).unwrap();
                state.apply(ColorAction::Shape { shape }).unwrap();
                for (x, y, hue) in [(95, 50, 150.), (50, 95, 240.), (5, 50, 330.), (50, 5, 60.)] {
                    let hue = hue + if shape == ColorShape::Circle { 24. } else { 0. };
                    let expected = state.wheel_hue_color_in(hue, RgbSpace::Srgb);
                    let pixel = &bytes[(y * side + x) * 4..][..4];
                    // Shared guide interpolation is within one byte of the exact
                    // hue curve; RGBA8 rounding adds at most another half byte.
                    for c in 0..3 {
                        assert!((pixel[c] as f32 - expected[c] * 255.).abs() <= 1.501);
                    }
                    assert_eq!(pixel[3], 255);
                }
            }
        }
    }
    #[test]
    fn half_precision_hue_guides_match_picker_colors_in_every_display_space() {
        let side = 101u32;
        let geometry = ColorWheelGeometry::new(side as f32).unwrap();
        let mut bytes = vec![0; side as usize * side as usize * 8];
        for space in RgbSpace::ALL {
            for display in RgbSpace::ALL {
                for shape in [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle] {
                    assert!(render_hue_ring_f16_in(side, shape, space, display, &mut bytes));
                    let mut state = ColorState::default();
                    state.set_rgb_space(space).unwrap();
                    state.apply(ColorAction::Shape { shape }).unwrap();
                    for (i, pixel) in bytes.as_chunks::<8>().0.iter().enumerate() {
                        let point = [(i % side as usize) as f32 + 0.5, (i / side as usize) as f32 + 0.5];
                        let radius = (point[0] - geometry.center[0]).hypot(point[1] - geometry.center[1]);
                        if radius < geometry.inner - 1. || radius > geometry.outer + 1. {
                            assert_eq!(*pixel, [0; 8], "transparent ring pixels have no color residue");
                        }
                        if radius < geometry.inner + 1. || radius > geometry.outer - 1. { continue; }
                        let hue = state.wheel_hue_at(&geometry, point);
                        let expected = state.wheel_hue_color_in(hue, display).into_iter().chain([1.]);
                        for (channel, expected) in pixel.as_chunks::<2>().0.iter().zip(expected) {
                            let actual = layer_core::color::f16::from_bits(u16::from_ne_bytes(*channel)).to_f32();
                            assert!((actual - expected).abs() <= 1. / 255.,
                                "{space:?}->{display:?} {shape:?} hue={hue}: {actual} != {expected}");
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn invalid_raster_requests_preserve_caller_buffers() {
        for shape in [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle] {
            for (side, hue) in [
                (0, 0.),
                (1, 0.),
                (2, f32::NAN),
                (2, f32::INFINITY),
                (3, 60.),
                (u32::MAX, 0.),
            ] {
                let mut bytes = [19; 16];
                assert!(!render_color_field(side, shape, hue, RgbSpace::Srgb, RgbSpace::Srgb, &mut bytes));
                assert_eq!(bytes, [19; 16]);
            }
            for side in [0, 3] {
                let mut bytes = [19; 16];
                assert!(!render_hue_guide_in(side, shape, RgbSpace::Srgb, RgbSpace::Srgb, &mut bytes));
                assert_eq!(bytes, [19; 16]);
                assert!(!render_hue_ring_f16_in(side, shape, RgbSpace::Srgb, RgbSpace::Srgb, &mut bytes));
                assert_eq!(bytes, [19; 16]);
            }
        }
    }
    fn close(a: [f32; 4], b: [f32; 4]) {
        assert!(
            a.into_iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5),
            "{a:?} != {b:?}"
        );
    }
    #[test]
    fn both_spaces_and_wheel_markers_roundtrip() {
        for shape in [ColorShape::Square, ColorShape::Triangle] {
            for r in [0., 0.2, 0.5, 1.] {
                for g in [0., 0.2, 0.5, 1.] {
                    for b in [0., 0.2, 0.5, 1.] {
                        let rgba = [r, g, b, 0.7];
                        let mut state = ColorState::default();
                        state.apply(ColorAction::Shape { shape }).unwrap();
                        let space = state.space();
                        close(
                            rgba,
                            from_components(components(rgba, space, 123.), space, 0.7),
                        );
                        state.set_rgba(rgba).unwrap();
                        let geometry = ColorWheelGeometry::new(212.).unwrap();
                        let point = state.marker(&geometry);
                        state
                            .apply(ColorAction::PickWheel {
                                part: ColorWheelPart::Field,
                                point,
                                size: 212.,
                            })
                            .unwrap();
                        close(rgba, state.rgba());
                    }
                }
            }
        }
    }
    #[test]
    fn hue_survives_white_black_and_slot_switches() {
        let mut state = ColorState::default();
        state.set_rgba([0., 0., 1., 1.]).unwrap();
        state.set_rgba([1.; 4]).unwrap();
        assert_eq!(state.components()[0], 240.);
        state
            .apply(ColorAction::Select {
                slot: ColorSlot::Background,
            })
            .unwrap();
        state.set_rgba([0., 1., 0., 1.]).unwrap();
        state.set_rgba([0., 0., 0., 1.]).unwrap();
        assert_eq!(state.components()[0], 120.);
        state
            .apply(ColorAction::Select {
                slot: ColorSlot::Transparent,
            })
            .unwrap();
        assert!(state.transparent());
        component(&mut state, 2, 50.);
        assert_eq!(state.slot, ColorSlot::Background);
        state.apply(ColorAction::Swap).unwrap();
        assert_eq!(state.components()[0], 240.);
    }
    #[test]
    fn hue_geometry_and_outside_drags_are_bounded() {
        let geometry = ColorWheelGeometry::new(128.).unwrap();
        let mut state = ColorState::default();
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Square,
            })
            .unwrap();
        for hue in (0..360).step_by(15) {
            let point = geometry.hue_marker(hue as f32);
            assert_eq!(
                geometry.hit(point, ColorSpace::Hsv),
                Some(ColorWheelPart::Hue)
            );
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Hue,
                    point,
                    size: 128.,
                })
                .unwrap();
            let delta = (state.components()[0] - hue as f32 + 180.).rem_euclid(360.) - 180.;
            assert!(delta.abs() < 0.001);
        }
        state
            .apply(ColorAction::Shape {
                shape: ColorShape::Triangle,
            })
            .unwrap();
        for point in [[-100., -100.], [1000., 50.], [64., 500.]] {
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Field,
                    point,
                    size: 128.,
                })
                .unwrap();
            assert!(state.rgba().into_iter().all(|v| (0.0..=1.0).contains(&v)));
        }
        let before = state.clone();
        assert!(
            state
                .apply(ColorAction::PickWheel {
                    part: ColorWheelPart::Hue,
                    point: [f32::NAN, 0.],
                    size: 128.
                })
                .is_err()
        );
        assert_eq!(state, before);
    }
}

#[cfg(test)]
mod managed_view_tests {
    use super::*;
    #[test]
    fn display_fields_match_exact_picker_definitions_without_mutating_them() {
        let side = 41u32;
        let geometry = ColorWheelGeometry::new(side as f32).unwrap();
        for space in RgbSpace::ALL {
            for shape in [ColorShape::Circle, ColorShape::Square, ColorShape::Triangle] {
                let mut state = ColorState::default();
                state.set_rgb_space(space).unwrap();
                state.apply(ColorAction::SetSlot {
                    slot: ColorSlot::Foreground,
                    color: RgbColor::new(space, [0.85, 0.35, 0.2, 1.]).unwrap(),
                }).unwrap();
                state.apply(ColorAction::Shape { shape }).unwrap();
                let original = state.clone();
                for display in [RgbSpace::Srgb, RgbSpace::DisplayP3] {
                    let mut bytes = vec![0; (side * side * 4) as usize];
                    assert!(state.render_field_in(side, display, &mut bytes));
                    for index in (0..(side * side) as usize).step_by(11) {
                        let point = [(index % side as usize) as f32 + 0.5,
                            (index / side as usize) as f32 + 0.5];
                        if geometry.hit_shape(point, shape) != Some(ColorWheelPart::Field) {
                            if shape == ColorShape::Triangle { assert_eq!(bytes[index*4..][..4], [0; 4]); }
                            continue;
                        }
                        let mut picked = state.clone();
                        picked.apply(ColorAction::PickWheel { part: ColorWheelPart::Field, point, size: side as f32 }).unwrap();
                        assert_eq!(picked.definition().space, space);
                        picked.validate().unwrap();
                        let expected = picked.definition().encoded_in(display).unwrap().map(|v| v.clamp(0.,1.));
                        for (actual, expected) in bytes[index*4..][..4].iter().zip(expected) {
                            assert!((*actual as f32 - expected*255.).abs() <= 0.6,
                                "{space:?} {shape:?} {display:?} {point:?}: {actual} != {expected}");
                        }
                    }
                    assert_eq!(state, original);
                }
            }
        }
    }

    #[test]
    fn arc_hits_follow_angles_and_leave_wheel_and_footer_controls_clear() {
        for size in [128., 144., 226., 264., 400., 1024.] {
            let arc = HdrIntensityArc::new(size).unwrap();
            let layout = ColorPanelLayout::with_hdr(size).unwrap();
            let sdr = ColorPanelLayout::new(size).unwrap();
            let wheel = ColorWheelGeometry::new(sdr.wheel[2]).unwrap();
            assert_eq!(arc.width, wheel.outer - wheel.inner);
            assert!(
                (arc.radius - arc.width * 0.5 - wheel.outer - (wheel.inner - wheel.disc_radius()))
                    .abs()
                    < 1e-4
            );
            assert_eq!(arc.marker_radius, wheel.marker_radius());
            let clearance = |b: [f32; 4], outer: f32| {
                (b[0] + b[2] * 0.5 - arc.center[0]).hypot(b[1] + b[3] * 0.5 - arc.center[1])
                    - b[2] * 0.5
                    - outer
            };
            for (old, new) in [sdr.foreground, sdr.background, sdr.transparent]
                .into_iter()
                .zip([layout.foreground, layout.background, layout.transparent])
            {
                assert!(
                    (clearance(old, wheel.outer) - clearance(new, arc.radius + arc.width * 0.5))
                        .abs()
                        < 1e-4
                );
                assert!(new[1] + new[3] <= layout.height());
            }
            assert!(!arc.contains(arc.center));
            for i in 0..=100 {
                let t = i as f32 / 100.;
                let p = arc.point(t);
                assert!((arc.fraction(p) - t).abs() < 1e-5);
                assert!(arc.contains(p));
                assert!(p[0] >= arc.width / 2. - 1e-4 && p[0] + arc.width / 2. <= size + 1e-4);
                for b in [
                    layout.foreground,
                    layout.background,
                    layout.transparent,
                    layout.swap,
                ] {
                    let distance = (p[0] - b[0] - b[2] / 2.).hypot(p[1] - b[1] - b[3] / 2.);
                    assert!(
                        distance > (arc.width + b[2]) / 2.,
                        "size={size} {p:?} {b:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn arc_caps_accept_contacts_at_docked_panel_sizes() {
        for size in [128., 144., 176., 226., 264., 400.] {
            let arc = HdrIntensityArc::new(size).unwrap();
            let layout = ColorPanelLayout::with_hdr(size).unwrap();
            for fraction in [0., 1.] {
                let point = arc.point(fraction);
                assert!(arc.contains(point), "size={size} fraction={fraction}");
                assert!((arc.fraction(point) - fraction).abs() < 1e-5);
                assert!(point[0] >= 0. && point[0] <= size);
                assert!(point[1] >= 0. && point[1] <= layout.height());
                assert!(point[0] >= layout.wheel[0] && point[0] <= layout.wheel[0] + layout.wheel[2]);
                assert!(point[1] >= layout.wheel[1] && point[1] <= layout.wheel[1] + layout.wheel[3]);
            }
        }
    }

    #[test]
    fn scaled_wheel_controls_scale_with_k_clear_ring_and_keep_twelve_px_readout() {
        for (k, expected_fg, expected_bg, expected_swap, expected_gap) in [
            (1.0_f32, 44.0_f32, 35.0_f32, 24.0_f32, 2.0_f32),
            (4.0 / 3.0, 59.0, 47.0, 32.0, 3.0),
            (1.5, 66.0, 53.0, 36.0, 3.0),
            (2.0, 88.0, 70.0, 48.0, 4.0),
        ] {
            let scale = crate::DrawerScale::from_factor(k);
            let full_stage = ColorPanelLayout::stage_for_wheel(scale.color_wheel_target()).unwrap().ceil();
            let layout = ColorPanelLayout::new_scaled(full_stage, Some(scale)).unwrap();
            assert_eq!(layout.foreground[2], expected_fg, "k={k}");
            assert_eq!(layout.background[2], expected_bg, "k={k}");
            assert_eq!(layout.transparent[2], expected_bg, "k={k}");
            assert_eq!(layout.edit[2], expected_swap, "k={k}");
            assert_eq!(layout.swap[2], expected_swap, "k={k}");
            assert_eq!(layout.swap[0] - (layout.background[0] + layout.background[2]), expected_gap, "k={k}");
            assert_eq!(ColorArcCaption::drawer_font_size(full_stage), 12.0, "k={k}");
            assert_eq!(ColorArcCaption::drawer_font_size(240.0), 12.0);
            assert!((ColorArcCaption::drawer_font_size(240.0) - ColorArcCaption::drawer_font_size(238.0)).abs() < 0.2);
            assert!((ColorArcCaption::font_size(240.0) - 240.0 * 0.044).abs() < 1e-4);
            let hdr = ColorPanelLayout::with_hdr_scaled(full_stage, Some(scale)).unwrap();
            assert_eq!(hdr.intensity_caption.font_size, 12.0, "hdr k={k}");
            for size in 128..=full_stage as u32 {
                let s = size as f32;
                let sdr = ColorPanelLayout::new_scaled(s, Some(scale)).unwrap();
                let c = s * 0.5;
                let outer = sdr.wheel[2] * 0.49;
                for b in [sdr.foreground, sdr.background, sdr.transparent, sdr.swap, sdr.edit, sdr.shapes[0], sdr.shapes[1]] {
                    assert!(
                        b[0] >= 0. && b[1] >= 0. && b[0] + b[2] <= s + 0.5 && b[1] + b[3] <= sdr.height() + 0.5,
                        "k={k} size={size}: {b:?}"
                    );
                    let d = (b[0] + b[2] * 0.5 - c).hypot(b[1] + b[3] * 0.5 - c);
                    assert!(d - b[2] * 0.5 >= outer - 0.5, "k={k} size={size}: {b:?} covers ring");
                }
                let hdr_l = ColorPanelLayout::with_hdr_scaled(s, Some(scale)).unwrap();
                let arc = HdrIntensityArc::new(s).unwrap();
                for fraction in [0., 0.25, 0.5, 0.75, 1.] {
                    let p = arc.point(fraction);
                    for b in [hdr_l.foreground, hdr_l.background, hdr_l.transparent, hdr_l.swap] {
                        let d = (p[0] - b[0] - b[2] * 0.5).hypot(p[1] - b[1] - b[3] * 0.5);
                        assert!(d > (arc.width + b[2]) * 0.5 - 0.5, "hdr k={k} size={size}: {b:?}");
                    }
                }
            }
            for room in [128., 200., 300., full_stage - 2., full_stage + 10.] {
                for hdr_on in [false, true] {
                    let fit = ColorPanelLayout::fit_scaled(full_stage, Some(room), 0., hdr_on, Some(scale)).unwrap();
                    let min_h = ColorPanelLayout::fit_scaled(128., None, 0., hdr_on, Some(scale)).unwrap().height;
                    if room >= min_h {
                        assert!(fit.height <= room + 0.001, "k={k} hdr={hdr_on} room={room}: {fit:?}");
                    }
                }
            }
        }
    }
}
