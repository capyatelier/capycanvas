//! Selection construction and settings. Hosts only supply native contacts/keys;
//! geometry, completion, cancellation, and the single history edit live here.
use crate::localization::{Localizer, MessageId};
use super::*;
pub use layer_core::SelectionMode;
use layer_core::{ Point, Selection};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionTool {
    Rectangle,
    Ellipse,
    #[default]
    Lasso,
    Polygon,
    Wand,
    Color,
    Brush,
    Tonal,
}
impl SelectionTool {
    pub const ALL: [Self; 8] = [
        Self::Rectangle,
        Self::Ellipse,
        Self::Lasso,
        Self::Polygon,
        Self::Wand,
        Self::Color,
        Self::Brush,
        Self::Tonal,
    ];
    pub fn command(self) -> CommandId {
        match self {
            Self::Rectangle => CommandId::RectangleSelect,
            Self::Ellipse => CommandId::EllipseSelect,
            Self::Lasso => CommandId::Lasso,
            Self::Polygon => CommandId::PolygonSelect,
            Self::Wand => CommandId::AutoSelect,
            Self::Color => CommandId::ColorSelect,
            Self::Brush => CommandId::SelectionBrush,
            Self::Tonal => CommandId::TonalSelect,
        }
    }
    pub fn canvas_tool(self, source: RegionSource) -> LayerCanvasTool {
        match self {
            Self::Lasso => LayerCanvasTool::Select,
            Self::Wand => LayerCanvasTool::Region {
                fill: false,
                source,
            },
            Self::Color => LayerCanvasTool::SelectColor { source },
            kind => LayerCanvasTool::Selection { kind },
        }
    }
    pub fn geometric(self) -> bool {
        matches!(self, Self::Rectangle | Self::Ellipse)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelectionConstraint {
    #[default]
    Free,
    Ratio,
    Size,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SelectionOptions {
    pub tool: SelectionTool,
    pub tonal: super::tonal_selection::TonalOptions,
    pub brush: super::painted_selections::SelectionBrushOptions,
    pub display: SelectionDisplayOptions,
    pub constraint: SelectionConstraint,
    pub from_center: bool,
    pub mode: SelectionMode,
    pub antialias: bool,
    pub feather: f32,
    pub constrain_angles: bool,
    pub ratio: [f32; 2],
    pub size: [f32; 2],
}
impl Default for SelectionOptions {
    fn default() -> Self {
        Self {
            tool: SelectionTool::Lasso,
            tonal: Default::default(),
            brush: Default::default(),
            display: Default::default(),
            constraint: SelectionConstraint::Free,
            from_center: false,
            mode: SelectionMode::New,
            antialias: true,
            feather: 0.,
            constrain_angles: false,
            ratio: [1., 1.],
            size: [256., 256.],
        }
    }
}
fn feather_control() -> NumericControl {
    NumericControl { mapping: crate::NumericMapping::LogMiddle { middle: 10. }, ..NumericControl::number(0., layer_render::SelectionRefinement::MAX_FEATHER as f64, 1., 1).unit("px") }
}
fn ratio_control() -> NumericControl {
    NumericControl { mapping: crate::NumericMapping::Log, ..NumericControl::number(0.01, 10000., 0.1, 2) }
}
fn size_control() -> NumericControl {
    NumericControl { mapping: crate::NumericMapping::Log, ..NumericControl::whole_pixels(1., 131072.) }
}
impl SelectionOptions {
    pub(crate) fn mode_command(mode: SelectionMode) -> crate::CommandId {
        match mode {
            SelectionMode::New => crate::CommandId::SelectionNew,
            SelectionMode::Add => crate::CommandId::SelectionAdd,
            SelectionMode::Subtract => crate::CommandId::SelectionSubtract,
            SelectionMode::Intersect => crate::CommandId::SelectionIntersect,
        }
    }
    fn field_mut(&mut self, id: &str) -> Option<&mut f32> {
        Some(match id {
            "selection_ratio_width" => &mut self.ratio[0],
            "selection_ratio_height" => &mut self.ratio[1],
            "selection_feather" => &mut self.feather,
            "selection_width" => &mut self.size[0],
            "selection_height" => &mut self.size[1],
            _ => return None,
        })
    }
    pub(super) fn default_value(id: &str) -> Option<f32> {
        let mut d = Self::default();
        d.field_mut(id).copied()
            .or_else(|| d.brush.fields().into_iter().find_map(|(k, _, v, _)| (k == id).then_some(v)))
    }
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        self.tonal.validate()?;
        self.brush.validate()?;
        self.display.validate()?;
        feather_control().validate(self.feather, MessageId::TOOL_CONTROL_SELECTION_TOOLS_FEATHER_RADIUS)?;
        for (value, label) in self.ratio.into_iter().zip([MessageId::TOOL_CONTROL_SELECTION_RATIO_WIDTH, MessageId::TOOL_CONTROL_SELECTION_RATIO_HEIGHT]) {
            ratio_control().validate(value, label)?;
        }
        for (value, label) in self.size.into_iter().zip([MessageId::TOOL_CONTROL_SELECTION_WIDTH, MessageId::TOOL_CONTROL_SELECTION_HEIGHT]) {
            size_control().validate(value, label)?;
            if value.fract() != 0. {
                return Err(NumericError::WholePixels { label: label.into() }.into());
            }
        }
        Ok(())
    }
    pub fn edge_controls(&self, localizer: &Localizer) -> Vec<ToolSetting> {
        vec![ToolSetting { preview: false,
            id: "selection_feather",
            label: localizer.text(MessageId::TOOL_CONTROL_SELECTION_TOOLS_FEATHER_RADIUS),
            label_id: MessageId::TOOL_CONTROL_SELECTION_TOOLS_FEATHER_RADIUS,
            group_id: MessageId::TOOL_CONTROL_GROUP_EDGES.key(),
            group: localizer.text(MessageId::TOOL_CONTROL_GROUP_EDGES),
            value: self.feather,
            numeric: feather_control(),
            details: Default::default(),
        }]
    }
    pub fn controls(&self, localizer: &Localizer) -> Vec<ToolSetting> {
        let (ids, labels, values, numeric) = match self.constraint {
            SelectionConstraint::Free => return Vec::new(),
            SelectionConstraint::Ratio => (
                ["selection_ratio_width", "selection_ratio_height"],
                [MessageId::TOOL_CONTROL_SELECTION_RATIO_WIDTH, MessageId::TOOL_CONTROL_SELECTION_RATIO_HEIGHT],
                self.ratio,
                ratio_control(),
            ),
            SelectionConstraint::Size => (
                ["selection_width", "selection_height"],
                [MessageId::TOOL_CONTROL_SELECTION_WIDTH, MessageId::TOOL_CONTROL_SELECTION_HEIGHT],
                self.size,
                size_control(),
            ),
        };
        (0..2)
            .map(|i| ToolSetting { preview: false,
                id: ids[i],
                label: localizer.text(labels[i]),
                label_id: labels[i],
                group_id: "",
                group: std::sync::Arc::from(""),
                value: values[i],
                numeric: numeric.clone(),
                details: Default::default(),
            })
            .collect()
    }
    pub fn edit(&mut self, id: &str, value: f32, localizer: &Localizer) -> Result<(), String> {
        let mut next = self.clone();
        *next.field_mut(id).ok_or("Unknown selection setting")? = value;
        next.validate().map_err(|reason| reason.message(localizer))?;
        *self = next;
        Ok(())
    }
    fn corners(&self, start: Point, end: Point, modifiers: Modifiers) -> (Point, Point) {
        constrained_corners(
            self.constraint,
            self.ratio,
            self.size,
            self.from_center || modifiers.alt,
            start,
            end,
            modifiers.shift,
        )
    }
}

/// Opposite corners of a rectangle dragged from `start` to `end`: a fixed
/// width-to-height `ratio`, a fixed `size`, or free. `centered` grows it about
/// `start`, and `square` forces 1:1 unless the size is fixed.
pub(super) fn constrained_corners(
    constraint: SelectionConstraint,
    ratio: [f32; 2],
    size: [f32; 2],
    centered: bool,
    start: Point,
    end: Point,
    square: bool,
) -> (Point, Point) {
    let mut dx = end.x - start.x;
    let mut dy = end.y - start.y;
    if constraint == SelectionConstraint::Size {
        let scale = if centered { 0.5 } else { 1. };
        dx = size[0] * scale * if dx < 0. { -1. } else { 1. };
        dy = size[1] * scale * if dy < 0. { -1. } else { 1. };
    } else if square || constraint == SelectionConstraint::Ratio {
        let ratio = if square { 1. } else { ratio[0] / ratio[1] };
        let width = dx.abs().max(dy.abs() * ratio);
        dx = width * if dx < 0. { -1. } else { 1. };
        dy = width / ratio * if dy < 0. { -1. } else { 1. };
    }
    (
        if centered {
            Point {
                x: start.x - dx,
                y: start.y - dy,
            }
        } else {
            start
        },
        Point {
            x: start.x + dx,
            y: start.y + dy,
        },
    )
}
#[derive(Clone, Default)]
pub(super) struct SelectionTools {
    pub options: SelectionOptions,
    hover: Option<Point>,
    pub(super) contact: bool,
    pub gesture_mode: Option<SelectionMode>,
    pub start_modifiers: Modifiers,
}
impl SelectionTools {
    pub(super) fn restore_contact(&mut self, mut before: Self) {
        before.options = self.options.clone();
        *self = before;
    }
    pub fn cancel(&mut self) -> bool {
        let active = self.contact || self.hover.is_some();
        self.contact = false;
        self.hover = None;
        self.gesture_mode = None;
        self.start_modifiers = Modifiers::default();
        active
    }
}


impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn refresh_selection_modifiers(&mut self, previous: Modifiers) -> UiChange {
        if previous == self.interaction.modifiers || self.layer_interaction.tool.selection_tool().is_none() {
            return UiChange::default();
        }
        if !self.interaction.modifiers.shift { self.selection_tools.start_modifiers.shift = false; }
        if !self.interaction.modifiers.alt { self.selection_tools.start_modifiers.alt = false; }
        self.refresh_tools();
        self.refresh_commands();
        self.changed(regions::BRUSH | regions::DOCUMENT | regions::COMMANDS, true)
    }

    pub(super) fn effective_selection_mode(&self) -> SelectionMode {
        if let Some(mode) = self.selection_tools.gesture_mode {
            return mode;
        }
        let keys = self.interaction.modifiers;
        if self.selection_brush_active() {
            return if keys.shift && !keys.alt {
                SelectionMode::Add
            } else if self.selection_tools.options.brush.subtract ^ keys.alt {
                SelectionMode::Subtract
            } else {
                SelectionMode::Add
            };
        }
        match (keys.shift, keys.alt) {
            (true, true) => SelectionMode::Intersect,
            (true, false) => SelectionMode::Add,
            (false, true) => SelectionMode::Subtract,
            _ if keys.command => SelectionMode::New,
            _ => self.selection_tools.options.mode,
        }
    }
    pub(super) fn selection_geometry_modifiers(&self) -> Modifiers {
        let mut keys = self.interaction.modifiers;
        keys.shift &= !self.selection_tools.start_modifiers.shift;
        keys.alt &= !self.selection_tools.start_modifiers.alt;
        keys
    }

    pub(super) fn selection_outline(&self) -> Vec<Point> {
        let LayerCanvasTool::Selection { kind } = self.layer_interaction.tool else {
            return Vec::new();
        };
        let points = &self.layer_interaction.path;
        if kind == SelectionTool::Polygon {
            let mut path = points.clone();
            if let Some(hover) = self.selection_tools.hover {
                path.push(hover);
            }
            return path;
        }
        let [start, end] = points.as_slice() else {
            return Vec::new();
        };
        if kind==SelectionTool::Tonal {return FigureShape::Rectangle.guide(*start,*end,1.);}
        if self.shape_waiting() { return Vec::new(); }
        let opts = &self.selection_tools.options;
        let mods = self.selection_geometry_modifiers();
        if opts.constraint != SelectionConstraint::Size && self.shape_face(*start, *end, self.shape_drag_square()).is_some() {
            let shape = if kind == SelectionTool::Rectangle { FigureShape::Rectangle } else { FigureShape::Ellipse };
            return self.projected_on_face(
                |e| opts.corners(Point::default(), e, mods),
                0.001, Point::default(),
                |c0, c1, _| super::figures::FigureOptions::default().shape(shape, [c0.x.into(), c0.y.into()], [c1.x.into(), c1.y.into()]),
            ).map_or_else(Vec::new, |(geom, _, _)| super::figures::flatten_geometry(&geom, 0.25));
        }
        let (start, end) = opts.corners(*start, *end, mods);
        // Use image-space precision, independent of view zoom, for the committed mask.
        if kind == SelectionTool::Rectangle {
            FigureShape::Rectangle.guide(start, end, 1.)
        } else {
            layer_core::ellipse_outline(start, end, 1., 4096)
        }
    }
    pub(super) fn finish_polygon_selection(&mut self) -> Result<(), String> {
        if self.layer_interaction.tool
            != (LayerCanvasTool::Selection {
                kind: SelectionTool::Polygon,
            })
            || self.layer_interaction.path.len() < 3
        {
            return Err("Choose at least three corners first".into());
        }
        let points = std::mem::take(&mut self.layer_interaction.path);
        self.commit_selection_points(points)?;
        self.selection_tools.cancel();
        self.refresh_tools();
        Ok(())
    }
    fn commit_selection_points(&mut self, points: Vec<Point>) -> Result<(), String> {
        // Reject empty/collinear gestures while allowing self-crossing outlines.
        let Some(a) = points.first() else {
            return Ok(());
        };
        let Some(b) = points.iter().find(|b| b != &a) else {
            return Ok(());
        };
        if !points
            .iter()
            .any(|p| ((b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)).abs() > 0.0001)
        {
            return Ok(());
        }
        self.commit_tool_selection(Selection::polygon(points).map_err(error)?)?;
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn repeated_selection(&self, selection: Selection) -> Selection {
        match self.layer_interaction.symmetry {
            Some(guide) => selection.repeated(guide),
            None => selection,
        }
    }
    pub(super) fn commit_tool_selection(&mut self, selection: Selection) -> Result<(), String> {
        let selection = self.repeated_selection(selection);
        if self.refines_selection() || self.layer_interaction.symmetry.is_some() {
            self.queue_selection(selection, self.selection_combination(layer_core::Affine::IDENTITY));
            Ok(())
        } else {
            self.set_mask_coverage(layer_core::SelectionTarget::Current, selection)
                .map(|_| ())
        }
    }
    fn refines_selection(&self) -> bool {
        let options = &self.selection_tools.options;
        self.effective_selection_mode() != SelectionMode::New || !options.antialias || options.feather > 0.
    }
    pub(super) fn selection_refinement(
        &self,
        basis: layer_core::Affine,
    ) -> Option<layer_render::SelectionRefinement> {
        self.refines_selection().then(|| self.selection_combination(basis))
    }
    fn selection_combination(&self, basis: layer_core::Affine) -> layer_render::SelectionRefinement {
        let options = &self.selection_tools.options;
        let mode = self.effective_selection_mode();
        layer_render::SelectionRefinement {
            resize: 0,
            mode,
            antialias: options.antialias,
            feather: options.feather,
            previous: if mode == SelectionMode::New {
                None
            } else {
                self.engine
                    .document()
                    .working.selection
                    .clone()
                    .map(std::sync::Arc::new)
            },
            source_to_document: basis,
            keep_canvas_edges: false,
        }
    }
    pub(super) fn selection_pen(
        &mut self,
        event: PenEvent,
        p: Point,
        kind: SelectionTool,
    ) -> Result<(), String> {
        if !matches!(
            kind,
            SelectionTool::Rectangle | SelectionTool::Ellipse | SelectionTool::Polygon
        ) {
            return Err("Invalid geometric selection tool".into());
        }
        // Closing at the first vertex takes precedence over angle snapping.
        let closing = kind == SelectionTool::Polygon
            && self.layer_interaction.path.len() >= 3
            && self.layer_interaction.path.first().is_some_and(|first| {
                (p.x - first.x).hypot(p.y - first.y) * self.state.camera.zoom <= 6.
            });
        let p = if kind == SelectionTool::Polygon
            && !closing
            && (self.selection_tools.options.constrain_angles
                || self.selection_geometry_modifiers().shift)
            && let Some(last) = self.layer_interaction.path.last()
        {
            let dx = p.x - last.x;
            let dy = p.y - last.y;
            let step = std::f32::consts::FRAC_PI_4;
            let angle = (dy.atan2(dx) / step).round() * step;
            let length = dx.hypot(dy);
            Point {
                x: last.x + angle.cos() * length,
                y: last.y + angle.sin() * length,
            }
        } else {
            p
        };
        match event.phase {
            PenPhase::Cancel => {
                self.cancel_layer_gesture()?;
            }
            PenPhase::Down => {
                self.selection_tools.contact = true;
                if self.layer_interaction.path.is_empty() { self.layer_interaction.symmetry = self.working_symmetry(); }
                if kind.geometric() {
                    let start = self.begin_shape_drag(p, false);
                    self.layer_interaction.path = vec![start, start];
                } else {
                    self.selection_tools.hover = Some(p);
                }
            }
            PenPhase::Move | PenPhase::Hover => {
                if kind == SelectionTool::Polygon && !self.layer_interaction.path.is_empty() {
                    self.selection_tools.hover = Some(p);
                } else if self.selection_tools.contact && self.layer_interaction.path.len() == 2 {
                    self.layer_interaction.path[1] = p;
                    self.update_shape_drag(p, self.selection_geometry_modifiers().shift, false);
                    return Ok(());
                }
            }
            PenPhase::Up if self.selection_tools.contact => {
                self.selection_tools.contact = false;
                if kind == SelectionTool::Polygon {
                    let points = &mut self.layer_interaction.path;
                    let near =
                        |a: Point| (p.x - a.x).hypot(p.y - a.y) * self.state.camera.zoom <= 6.;
                    if points.len() >= 3 && near(points[0]) {
                        self.finish_polygon_selection()?;
                    } else if points.last().is_none_or(|last| !near(*last)) {
                        points.push(p);
                        self.selection_tools.hover = Some(p);
                    }
                } else if self.layer_interaction.path.len() == 2 {
                    self.layer_interaction.path[1] = p;
                    self.update_shape_drag(p, self.selection_geometry_modifiers().shift, true);
                    let points = if self.shape_drag_discards() { Vec::new() } else { self.selection_outline() };
                    self.layer_interaction.path.clear();
                    self.rulers.shape_drag = None;
                    self.commit_selection_points(points)?;
                    self.selection_tools.cancel();
                }
            }
            _ => (),
        }
        self.layer_interaction.changed = true;
        Ok(())
    }
    pub(super) fn hover_polygon(&mut self, event: PenEvent) {
        if self.layer_interaction.tool.selection_tool() == Some(SelectionTool::Polygon)
            && !self.selection_tools.contact && !self.layer_interaction.path.is_empty()
            && let Err(cause) = self.layer_pen(event) { self.notify(cause); }
    }
    pub(super) fn remove_polygon_point(&mut self) {
        self.layer_interaction.path.pop();
        if self.layer_interaction.path.is_empty() {
            self.selection_tools.cancel();
        }
        self.layer_interaction.changed = true;
        self.refresh_tools();
    }
    pub(super) fn selection_key(&mut self, key: &str) -> Result<bool, String> {
        if self.layer_interaction.tool
            != (LayerCanvasTool::Selection {
                kind: SelectionTool::Polygon,
            })
            || self.layer_interaction.path.is_empty()
        {
            return Ok(false);
        }
        match key {
            "enter" => {
                if self.layer_interaction.path.len() >= 3 {
                    self.finish_polygon_selection()?;
                }
            }
            "backspace" | "delete" => self.remove_polygon_point(),
            _ => return Ok(false),
        }
        self.refresh_tools();
        Ok(true)
    }
}
