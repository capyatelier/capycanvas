use super::*;
use std::collections::BTreeMap;
use std::sync::Arc;

variants! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum ToolSlotId {
        Drawing, Marquee, Lasso, AutomaticSelection, ManualSelection, Healing,
        PhotoFill, #[serde(alias = "lasso_fill")] Fill, Blend, Retouch, Operation, Figure, Text, Ruler, Gradient,
        Paint, PhotoRetouch, Bucket,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolVariant {
    Command { command: CommandId },
    BrushGroup { group: ToolGroup },
    BrushSet { set: crate::brush_library::SetKey },
    BrushPreset { id: u32 },
    Figure { shape: FigureShape },
    Balloon { shape: BalloonShape },
    Ruler { kind: RulerKind },
    Gradient {shape:layer_core::GradientShape},
}
const FILL_AND_SHAPE_SETS: [ToolSlotId; 5] = [ToolSlotId::Fill, ToolSlotId::Gradient, ToolSlotId::Figure, ToolSlotId::Text, ToolSlotId::Ruler];

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerPickerSource {
    Set { key: DrawerPickerSetKey },
    Search,
    List,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerPickerSetKey {
    Slot { slot: ToolSlotId },
    FilterCategory { category: Arc<str> },
    FontGroup { group: crate::fonts::FontGroup },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerPickerRowKey {
    Tool { variant: ToolVariant },
    Filter { id: Arc<str> },
    Font { pick: crate::fonts::FontPick },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrawerPickerSetStart { Joined, Line, Caption { text: Arc<str> } }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DrawerPickerSet {
    pub key: DrawerPickerSetKey, pub label: Arc<str>, pub icon: &'static str, pub count: usize, pub selected: bool,
    pub start: DrawerPickerSetStart,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DrawerPickerRow {
    pub key: DrawerPickerRowKey,
    pub location: Option<String>,
    #[serde(default)]
    pub section: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorite: Option<bool>,
    pub item: ToolSetItem,
}

impl DrawerPickerSet {
    pub fn accessible_name(&self, l: &Localizer) -> String {
        if self.count == 0 || !matches!(self.key, DrawerPickerSetKey::FontGroup { .. }) { return self.label.to_string(); }
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", &*self.label);
        args.set("note", self.count.to_string());
        l.format(MessageId::FONTS_A11Y_NOTE, &args)
    }
}

impl DrawerPickerRow {
    pub fn favorite_action(&self, l: &Localizer) -> Option<crate::BrushSwipeAction> {
        let (DrawerPickerRowKey::Font { pick }, Some(favorite)) = (&self.key, self.favorite) else { return None };
        let (id, label, icon) = if favorite { ("unpin", MessageId::BRUSH_LIBRARY_UNPIN_SHORT, "layer-star-symbolic") } else { ("pin", MessageId::BRUSH_LIBRARY_PIN_SHORT, "layer-star-fill-symbolic") };
        let action = UiAction::Text { action: crate::TextAction::FavoriteFont { pick: pick.clone(), favorite: !favorite } };
        Some(crate::BrushSwipeAction { id, label: l.text(label), icon, tone: crate::BrushSwipeTone::Standard, enabled: true, action })
    }
    pub fn menu(&self, l: &Localizer) -> Option<crate::ContextMenu> {
        let label = if self.favorite? { MessageId::BRUSH_LIBRARY_UNPIN } else { MessageId::BRUSH_LIBRARY_PIN };
        let favorite = crate::ContextMenuItem::command(l.text(label).to_string(), self.favorite_action(l)?.action);
        Some(crate::ContextMenu { title: self.item.label.to_string(), sections: vec![vec![favorite]] })
    }
    pub fn accessible_name(&self, l: &Localizer) -> String {
        let named = |id: MessageId, name: &str, note: &str| {
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", name);
            args.set("note", note);
            l.format(id, &args)
        };
        let name = if self.favorite == Some(true) { named(MessageId::FONTS_A11Y_FAVORITE, &self.item.label, "") } else { self.item.label.to_string() };
        self.location.as_deref().filter(|_| self.favorite.is_some()).map_or(name.clone(), |note| named(MessageId::FONTS_A11Y_NOTE, &name, note))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DrawerPickerView {
    pub picker: DrawerPicker, pub title: Arc<str>, pub source: DrawerPickerSource,
    pub set_title: Arc<str>, pub sets: Vec<DrawerPickerSet>, pub rows: Vec<DrawerPickerRow>, pub search_query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<Arc<str>>,
    pub sample: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DrawerPickerState { pub set: Option<DrawerPickerSetKey>, pub query: String }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ToolControlGroup {
    Slot(ToolSlotId),
    FillAndShape,
    Select,
    Brush(Tool),
    Drawing,
    Sculpt,
    Selection,
    Navigation,
}

fn select_sections(vector_editing: bool) -> &'static [&'static [CommandId]] {
    if vector_editing {
        &[
            &[CommandId::Move, CommandId::EditPoints, CommandId::CorrectLine],
            &[
                CommandId::Lasso,
                CommandId::RectangleSelect,
                CommandId::EllipseSelect,
                CommandId::PolygonSelect,
            ],
            &[
                CommandId::AutoSelect,
                CommandId::ColorSelect,
                CommandId::TonalSelect,
            ],
            &[CommandId::SelectionBrush],
            &[CommandId::Crop],
        ]
    } else {
        &[
            &[
                CommandId::Lasso,
                CommandId::RectangleSelect,
                CommandId::EllipseSelect,
                CommandId::PolygonSelect,
            ],
            &[
                CommandId::AutoSelect,
                CommandId::ColorSelect,
                CommandId::TonalSelect,
            ],
            &[CommandId::SelectionBrush],
            &[CommandId::Move, CommandId::Crop],
        ]
    }
}

impl DrawerPicker {
    pub(crate) const fn tool_group(self) -> Option<ToolControlGroup> {
        match self {
            Self::Brush { family } => Some(ToolControlGroup::for_brush_family(family)),
            Self::FillAndShape => Some(ToolControlGroup::FillAndShape),
            Self::Select => Some(ToolControlGroup::Select),
            Self::Filters | Self::Fonts => None,
        }
    }
}
impl ToolbarControl {
    pub(crate) fn tool_group_in(self, fixed_settings: bool) -> Option<ToolControlGroup> {
        let group = self.tool_group();
        if !fixed_settings {
            return group;
        }
        match (self, group) {
            (_, Some(ToolControlGroup::Slot(ToolSlotId::Fill | ToolSlotId::Bucket))) => Some(ToolControlGroup::FillAndShape),
            (Self::Command { command: CommandId::Select | CommandId::Lasso }, _) => Some(ToolControlGroup::Select),
            (Self::ToolSlot { .. }, _) => self.sketch_brush_family().map(ToolControlGroup::for_brush_family).or(group),
            _ => group,
        }
    }
    pub(crate) fn sketch_picker(self) -> Option<DrawerPicker> {
        match self.tool_group_in(true)? {
            ToolControlGroup::FillAndShape => Some(DrawerPicker::FillAndShape),
            ToolControlGroup::Select => Some(DrawerPicker::Select),
            _ => self.sketch_brush_family().map(|family| DrawerPicker::Brush { family }),
        }
    }
    pub(crate) fn tool_group(self) -> Option<ToolControlGroup> {
        use ToolControlGroup as G;
        Some(match self {
            Self::ToolSlot { slot } => G::Slot(slot),
            Self::Command { command } => match command {
                CommandId::DrawingBrush => G::Drawing,
                CommandId::Sculpt => G::Sculpt,
                CommandId::Select => G::Selection,
                CommandId::Hand | CommandId::RotateView => G::Navigation,
                CommandId::Figure => G::Slot(ToolSlotId::Figure),
                CommandId::Text | CommandId::Balloon => G::Slot(ToolSlotId::Text),
                CommandId::Ruler => G::Slot(ToolSlotId::Ruler),
                CommandId::Gradient => G::Slot(ToolSlotId::Gradient),
                CommandId::Move | CommandId::EditPoints | CommandId::CorrectLine => G::Slot(ToolSlotId::Operation),
                CommandId::Fill | CommandId::LassoFill | CommandId::EncloseFill | CommandId::PaintUnfilled => G::Slot(ToolSlotId::Fill),
                _ => G::Brush(command.paint_tool()?),
            },
            _ => return None,
        })
    }
    pub fn has_variants(self) -> bool {
        self.tool_group().is_some_and(|group| match group {
            ToolControlGroup::Slot(slot) => slot.variants().len() > 1,
            ToolControlGroup::Brush(tool) => tools::brush_ids().filter(|&id| tools::tool(id) == tool).take(2).count() > 1,
            _ => true,
        })
    }
}
impl ToolControlGroup {
    pub(crate) const fn for_brush_family(family: crate::BrushSetFamily) -> Self {
        match family {
            crate::BrushSetFamily::Drawing => Self::Drawing,
            crate::BrushSetFamily::Sculpt => Self::Sculpt,
            crate::BrushSetFamily::Eraser => Self::Brush(Tool::Eraser),
        }
    }
    fn uses_sets_in(self, resolved: &crate::brush_library::ResolvedLibrary) -> bool {
        match self {
            Self::Drawing | Self::Sculpt => true,
            Self::Brush(tool) => !tools::is_retouching(tool)
                && resolved.sets_of(crate::brush_library::library_tool(tool))
                    .iter().copied().filter(|&s| resolved.first_brush_in_set(s).is_some()).take(2).count() > 1,
            _ => false,
        }
    }
    fn variants_in(self, faces: &crate::brush_library::LibraryFaces) -> Vec<ToolVariant> {
        use crate::brush_library::{BrushSetFamily, SetKey, library_tool};
        let resolved = &faces.resolved;
        let set_variant = |set: SetKey| match set {
            SetKey::Builtin(group) => ToolVariant::BrushGroup { group },
            SetKey::Own(_) => ToolVariant::BrushSet { set },
        };
        let visible_set = |set: SetKey| resolved.first_brush_in_set(set).is_some();
        match self {
            Self::Slot(slot) => {
                let mut out = Vec::new();
                let mut seen_tools = Vec::new();
                for &variant in slot.variants() {
                    match variant {
                        ToolVariant::BrushGroup { group } => {
                            let tool = library_tool(group.tool());
                            if !seen_tools.contains(&tool) {
                                seen_tools.push(tool);
                                if resolved.has_custom_order {
                                    for &set in resolved.sets_of(tool) {
                                        if !visible_set(set) { continue; }
                                        out.push(set_variant(set));
                                    }
                                } else {
                                    for &v in slot.variants() {
                                        if let ToolVariant::BrushGroup { group: g } = v
                                            && library_tool(g.tool()) == tool
                                            && visible_set(SetKey::Builtin(g))
                                        {
                                            out.push(ToolVariant::BrushGroup { group: g });
                                        }
                                    }
                                    for &set in resolved.sets_of(tool) {
                                        if matches!(set, SetKey::Own(_)) && visible_set(set) {
                                            out.push(ToolVariant::BrushSet { set });
                                        }
                                    }
                                }
                            }
                        }
                        _ => out.push(variant),
                    }
                }
                out
            }
            Self::Navigation => [CommandId::Hand, CommandId::RotateView].into_iter().map(command).collect(),
            Self::Selection => SelectionTool::ALL.into_iter().map(|t| command(t.command())).collect(),
            Self::Brush(tool) => {
                let sets: Vec<_> = resolved.sets_of(library_tool(tool)).iter().copied().filter(|&s| visible_set(s)).collect();
                if self.uses_sets_in(resolved) {
                    sets.into_iter().map(set_variant).collect()
                } else {
                    sets.into_iter().flat_map(|s| resolved.brushes_of(s).iter().copied())
                        .filter(|&id| !tools::is_retouching(tool) || faces.brushes.get(&id).is_some_and(|f| f.tool == tool))
                        .map(|id| ToolVariant::BrushPreset { id }).collect()
                }
            }
            Self::Drawing => resolved.sets_of_family(BrushSetFamily::Drawing).iter().copied().filter(|&s| visible_set(s)).map(set_variant).collect(),
            Self::Sculpt => resolved.sets_of_family(BrushSetFamily::Sculpt).iter().copied().filter(|&s| visible_set(s)).map(set_variant).collect(),
            Self::FillAndShape => FILL_AND_SHAPE_SETS.into_iter().flat_map(|s| s.variants().iter().copied()).collect(),
            Self::Select => select_sections(true)
                .iter()
                .flat_map(|section| section.iter().copied())
                .map(command)
                .collect(),
        }
    }
    fn contains_in(self, variant: ToolVariant, faces: &crate::brush_library::LibraryFaces) -> bool {
        use crate::brush_library::{BrushSetFamily, SetKey, library_tool};
        let variant_set = match variant {
            ToolVariant::BrushGroup { group } => Some(SetKey::Builtin(group)),
            ToolVariant::BrushSet { set } => Some(set),
            _ => None,
        };
        match self {
            Self::Slot(slot) => slot.member_in(variant, faces).is_some(),
            Self::FillAndShape => FILL_AND_SHAPE_SETS.iter().any(|s| s.variants().contains(&variant)),
            Self::Select => matches!(
                variant,
                ToolVariant::Command { command }
                    if SelectionTool::ALL.iter().any(|t| t.command() == command)
                        || matches!(command, CommandId::Move | CommandId::EditPoints | CommandId::CorrectLine | CommandId::Crop)
            ),
            Self::Navigation => matches!(variant, ToolVariant::Command { command: CommandId::Hand | CommandId::RotateView }),
            Self::Selection => matches!(variant, ToolVariant::Command { command } if SelectionTool::ALL.iter().any(|t| t.command() == command)),
            Self::Brush(tool) => if self.uses_sets_in(&faces.resolved) {
                variant_set.is_some_and(|s| faces.resolved.set_has_tool(s, tool))
            } else if tool == Tool::Eraser && variant == command(CommandId::Eraser) {
                true
            } else if let ToolVariant::BrushPreset { id } = variant {
                faces.brush_face(id).is_some_and(|f| if tools::is_retouching(tool) { f.tool == tool } else { library_tool(f.tool) == library_tool(tool) })
            } else {
                false
            },
            Self::Drawing => variant_set.is_some_and(|s| faces.resolved.set_in_family(s, BrushSetFamily::Drawing)),
            Self::Sculpt => variant_set.is_some_and(|s| faces.resolved.set_in_family(s, BrushSetFamily::Sculpt)),
        }
    }
    fn active(self, state: &UiState) -> bool {
        match self {
            Self::Slot(slot) => slot.active(state).is_some(),
            Self::FillAndShape => FILL_AND_SHAPE_SETS.iter().any(|s| s.active(state).is_some()),
            Self::Select => state.layer_tools.tool.selection_tool().is_some()
                || (state.layer_tools.tool == LayerCanvasTool::Move && !state.layer_tools.vector_transform_active)
                || matches!(
                    state.layer_tools.tool,
                    LayerCanvasTool::EditPoints | LayerCanvasTool::CorrectLine | LayerCanvasTool::Crop | LayerCanvasTool::RefineEdge
                ),
            Self::Navigation => matches!(state.layer_tools.tool, LayerCanvasTool::Hand | LayerCanvasTool::RotateView),
            Self::Selection => state.layer_tools.tool.selection_tool().is_some(),
            Self::Brush(tool) => state.layer_tools.tool == LayerCanvasTool::Paint
                && if state.is_erasing() {
                    tool == Tool::Eraser
                } else {
                    state.library_faces.brush_memory_tool(state.brush.preset, state.brush.tool) == tool
                },
            Self::Drawing => state.layer_tools.tool == LayerCanvasTool::Paint
                && !state.is_erasing()
                && state.library_faces.brush_family(state.brush.preset, state.brush.tool) == Some(crate::BrushSetFamily::Drawing),
            Self::Sculpt => state.layer_tools.tool == LayerCanvasTool::Paint
                && !state.is_erasing()
                && state.library_faces.brush_family(state.brush.preset, state.brush.tool) == Some(crate::BrushSetFamily::Sculpt),
        }
    }
}
const fn command(command: CommandId) -> ToolVariant {
    ToolVariant::Command { command }
}
impl ToolSlotId {
    fn member_for_resolved<'a>(
        self,
        variant: ToolVariant,
        preset_info: impl FnOnce(u32) -> Option<(u32, crate::brush_library::SetKey, Tool)>,
        set_tools: impl Fn(crate::brush_library::SetKey) -> &'a [Tool],
    ) -> Option<ToolVariant> {
        let match_tool = |base: Option<u32>, set: crate::brush_library::SetKey, op_tool: Tool| -> Option<ToolVariant> {
            let lib_tool = crate::brush_library::library_tool(op_tool);
            if let Some(b) = base
                && self.variants().contains(&ToolVariant::BrushPreset { id: b })
                && (if tools::is_retouching(op_tool) { tools::tool(b) == op_tool } else { crate::brush_library::library_tool(tools::tool(b)) == lib_tool })
            {
                return Some(ToolVariant::BrushPreset { id: b });
            }
            if let crate::brush_library::SetKey::Builtin(group) = set
                && crate::brush_library::library_tool(group.tool()) == lib_tool
                && self.variants().contains(&ToolVariant::BrushGroup { group })
            {
                return Some(ToolVariant::BrushGroup { group });
            }
            self.variants().iter().copied().find(|m| match *m {
                ToolVariant::BrushGroup { group } => crate::brush_library::library_tool(group.tool()) == lib_tool,
                ToolVariant::Command { command } => command.paint_tool().is_some_and(|t| {
                    if tools::is_retouching(op_tool) { t == op_tool } else { crate::brush_library::library_tool(t) == lib_tool }
                }),
                _ => false,
            })
        };
        match variant {
            ToolVariant::BrushPreset { id } => {
                let (b, s, t) = preset_info(id)?;
                match_tool(Some(b), s, t)
            }
            ToolVariant::BrushGroup { group } => {
                let set = crate::brush_library::SetKey::Builtin(group);
                match_tool(None, set, group.tool())
            }
            ToolVariant::BrushSet { set } => {
                set_tools(set).iter().copied().find_map(|t| match_tool(None, set, t))
            }
            _ => self.variants().contains(&variant).then_some(variant),
        }
    }
    pub fn member_in_library(self, variant: ToolVariant, tools: &ToolMemory, resolved: &crate::brush_library::ResolvedLibrary) -> Option<ToolVariant> {
        self.member_for_resolved(
            variant,
            |id| tools.exists(id).then(|| Some((tools.base_id(id), tools.effective_set(resolved, id)?, tools.operation_tool(id).ok()?))).flatten(),
            |set| resolved.tools_of_set(set),
        )
    }
    pub(crate) fn member_in(self, variant: ToolVariant, faces: &crate::brush_library::LibraryFaces) -> Option<ToolVariant> {
        self.member_for_resolved(
            variant,
            |id| faces.brush_face(id).map(|f| (f.base, f.set, f.tool)).or_else(|| {
                let base = faces.fallback_brush(id)?;
                Some((base, crate::brush_library::SetKey::Builtin(tools::group(base)), tools::tool(base)))
            }),
            |set| faces.resolved.tools_of_set(set),
        )
    }
    fn active(self, state: &UiState) -> Option<ToolVariant> {
        self.variants()
            .iter()
            .copied()
            .find(|variant| variant.is_active(state) && self.member_in(*variant, &state.library_faces).is_some())
            .or_else(|| {
                (state.layer_tools.tool == LayerCanvasTool::Paint && !state.is_erasing())
                    .then(|| self.member_in(ToolVariant::BrushPreset { id: state.brush.preset }, &state.library_faces))
                    .flatten()
            })
    }
    pub fn variants(self) -> &'static [ToolVariant] {
        use CommandId as C;
        use ToolVariant as V;
        match self {
            Self::Drawing => {
                const {
                    &[
                        command(C::Brush),
                        command(C::Pen),
                        command(C::Pencil),
                        command(C::Airbrush),
                    ]
                }
            }
            Self::Marquee => const { &[command(C::RectangleSelect), command(C::EllipseSelect)] },
            Self::Lasso => const { &[command(C::Lasso), command(C::PolygonSelect)] },
            Self::AutomaticSelection => {
                const { &[command(C::AutoSelect), command(C::ColorSelect), command(C::TonalSelect)] }
            }
            Self::ManualSelection => {
                const {
                    &[
                        command(C::Lasso),
                        command(C::RectangleSelect),
                        command(C::EllipseSelect),
                        command(C::PolygonSelect),
                        command(C::SelectionBrush),
                    ]
                }
            }
            Self::Healing => const { &[command(C::SpotHeal), command(C::Heal)] },
            Self::PhotoFill => {
                const {
                    &[
                        V::Gradient {shape:layer_core::GradientShape::Linear},
                        V::Gradient {shape:layer_core::GradientShape::Radial},
                        V::Gradient {shape:layer_core::GradientShape::Reflected},
                        command(C::Fill),
                        command(C::LassoFill),
                        command(C::EncloseFill),
                        command(C::PaintUnfilled),
                    ]
                }
            }
            Self::Fill => const { &[command(C::Fill), command(C::LassoFill), command(C::EncloseFill), command(C::PaintUnfilled)] },
            Self::Blend => const { &[
                V::BrushGroup { group: ToolGroup::Blend },
                V::BrushGroup { group: ToolGroup::WetPaint },
                V::BrushGroup { group: ToolGroup::Effects },
            ] },
            Self::Retouch => const { &[
                V::BrushPreset { id: DefaultBrushPreset::CloneStamp as u32 },
                V::BrushPreset { id: DefaultBrushPreset::HealingBrush as u32 },
                V::BrushPreset { id: DefaultBrushPreset::SpotHealingBrush as u32 },
            ] },
            Self::Operation => const { &[command(C::ScaleRotate), command(C::Move), command(C::EditPoints), command(C::CorrectLine), command(C::Crop)] },
            Self::Figure => {
                const {
                    &[
                        V::Figure {
                            shape: FigureShape::Line,
                        },
                        V::Figure {
                            shape: FigureShape::Rectangle,
                        },
                        V::Figure {
                            shape: FigureShape::Ellipse,
                        },
                        V::Figure { shape: FigureShape::Polygon },
                        V::Figure { shape: FigureShape::Star },
                        V::Figure {
                            shape: FigureShape::Path,
                        },
                    ]
                }
            }
            Self::Text => const {
                &[
                    command(C::Text),
                    V::Balloon { shape: BalloonShape::Oval },
                    V::Balloon { shape: BalloonShape::Rounded },
                    V::Balloon { shape: BalloonShape::Cloud },
                    V::Balloon { shape: BalloonShape::Burst },
                    V::Balloon { shape: BalloonShape::Wavy },
                ]
            },
            Self::Ruler => {
                const {
                    &[
                        V::Ruler {
                            kind: RulerKind::Straight,
                        },
                        V::Ruler {
                            kind: RulerKind::Radial,
                        },
                        V::Ruler {
                            kind: RulerKind::Symmetry,
                        },
                        V::Ruler {
                            kind: RulerKind::Perspective,
                        },
                        V::Ruler {
                            kind: RulerKind::Ellipse,
                        },
                    ]
                }
            }
            Self::Gradient => {
                const {
                    &[
                        V::Gradient {shape:layer_core::GradientShape::Linear},
                        V::Gradient {shape:layer_core::GradientShape::Radial},
                        V::Gradient {shape:layer_core::GradientShape::Reflected},
                    ]
                }
            }
            Self::Paint => const { &[
                V::BrushGroup { group: ToolGroup::Paint },
                V::BrushGroup { group: ToolGroup::Watercolor },
                V::BrushGroup { group: ToolGroup::Oil },
                V::BrushGroup { group: ToolGroup::Airbrush },
            ] },
            Self::PhotoRetouch => const { &[
                V::BrushGroup { group: ToolGroup::Retouch },
                V::BrushGroup { group: ToolGroup::Blend },
                V::BrushGroup { group: ToolGroup::WetPaint },
                V::BrushGroup { group: ToolGroup::Effects },
                V::BrushGroup { group: ToolGroup::Liquify },
            ] },
            Self::Bucket => const { &[
                command(C::Fill),
                command(C::LassoFill),
                command(C::EncloseFill),
                command(C::PaintUnfilled),
                V::Gradient {shape:layer_core::GradientShape::Linear},
                V::Gradient {shape:layer_core::GradientShape::Radial},
                V::Gradient {shape:layer_core::GradientShape::Reflected},
            ] },
        }
    }
    pub(crate) fn label(self, localization: &Localizer) -> String {
        match self {
            Self::Drawing => CommandId::DrawingBrush
                .localized_label(localization)
                .to_string(),
            Self::ManualSelection => CommandId::Select.localized_label(localization).to_string(),
            Self::Operation => localization.text(MessageId::COMMAND_MOVE).to_string(),
            Self::Figure => CommandId::Figure.localized_label(localization).to_string(),
            Self::Text => CommandId::Text.localized_label(localization).to_string(),
            Self::Ruler => CommandId::Ruler.localized_label(localization).to_string(),
            Self::Blend => CommandId::Blend.localized_label(localization).to_string(),
            Self::Retouch | Self::PhotoRetouch => ToolGroup::Retouch.localized_label(localization).to_string(),
            Self::Paint => ToolGroup::Paint.localized_label(localization).to_string(),
            Self::Fill | Self::Bucket => localization.text(MessageId::TOOL_FAMILY_FILL).to_string(),
            Self::Gradient => CommandId::Gradient
                .localized_label(localization)
                .to_string(),
            _ => {
                let mut commands = Vec::new();
                for variant in self.variants() {
                    let id = variant.command();
                    if !commands.contains(&id) {
                        commands.push(id);
                    }
                }
                commands
                    .iter()
                    .map(|c| c.localized_label(localization).to_string())
                    .collect::<Vec<_>>()
                    .join(" / ")
            }
        }
    }
}
impl ToolVariant {
    pub fn opens_set(self) -> bool {
        match self {
            Self::BrushGroup { .. } | Self::BrushSet { .. } | Self::Figure { .. } => true,
            Self::Command { command } => command.paint_tool().is_some_and(|tool|
                tools::brush_ids().filter(|&id| tools::tool(id) == tool).take(2).count() > 1),
            _ => false,
        }
    }
    pub fn command(self) -> CommandId {
        match self {
            Self::Command { command } => command,
            Self::BrushGroup { group } => group.tool().command(),
            Self::BrushSet { set } => match set {
                crate::brush_library::SetKey::Builtin(group) => group.tool().command(),
                crate::brush_library::SetKey::Own(_) => CommandId::Brush,
            },
            Self::BrushPreset { id } => preset(id).map(|_| tools::tool(id).command()).unwrap_or(CommandId::Brush),
            Self::Figure { .. } => CommandId::Figure,
            Self::Balloon { .. } => CommandId::Balloon,
            Self::Ruler { .. } => CommandId::Ruler,
            Self::Gradient { .. } => CommandId::Gradient,
        }
    }
    pub(crate) fn command_in(self, faces: &crate::brush_library::LibraryFaces) -> CommandId {
        match self {
            Self::BrushPreset { id } => faces.brush_face(id).map_or_else(|| self.command(), |f| f.tool.command()),
            Self::BrushGroup { group } => group.tool().command(),
            Self::BrushSet { set } => faces.resolved.primary_tool_of_set(set).map_or_else(|| self.command(), Tool::command),
            _ => self.command(),
        }
    }
    pub(crate) fn control(self) -> ToolbarControl {
        match self {
            Self::BrushPreset { id } => ToolbarControl::Brush { id },
            Self::BrushSet { set } => ToolbarControl::BrushSet { set },
            _ => ToolbarControl::Command { command: self.command() },
        }
    }
    pub(crate) fn icon(self) -> &'static str {
        match self {
            Self::Command { command } => command.icon().unwrap_or("menu"),
            Self::BrushGroup { group } => group.icon(),
            Self::BrushSet { set } => match set {
                crate::brush_library::SetKey::Builtin(group) => group.icon(),
                crate::brush_library::SetKey::Own(_) => "paint",
            },
            Self::BrushPreset { id } => preset(id).map(|_| tools::icon(id)).unwrap_or("brush"),
            Self::Figure { shape } => match shape {
                FigureShape::Line => "line",
                FigureShape::Rectangle => "rectangle",
                FigureShape::Ellipse => "ellipse",
                FigureShape::Polygon => "polygon",
                FigureShape::Star => "star",
                FigureShape::Path => "path",
            },
            Self::Balloon { shape } => shape.icon(),
            Self::Ruler { kind } => match kind {
                RulerKind::Straight => "ruler",
                RulerKind::Radial => "ruler-radial",
                RulerKind::Symmetry => "ruler-symmetry",
                RulerKind::Perspective => "ruler-perspective",
                RulerKind::Ellipse => "ruler-ellipse",
            },
            Self::Gradient {shape}=>match shape {layer_core::GradientShape::Linear=>"gradient",layer_core::GradientShape::Radial=>"gradient-radial",layer_core::GradientShape::Reflected=>"gradient-reflected"},
        }
    }
    pub(crate) fn icon_in(self, state: &UiState) -> &'static str {
        match self {
            Self::Command { command } => crate::header::command_icon(state, command).unwrap_or(self.icon()),
            Self::BrushPreset { id } => state.library_faces.brush_face(id).map_or_else(|| self.icon(), |f| f.icon),
            Self::BrushSet { set } => state.library_faces.sets.get(&set).map_or_else(|| self.icon(), |f| f.icon),
            _ => self.icon(),
        }
    }
    pub(crate) fn label_in(self, state: &UiState) -> String {
        match self {
            Self::Command { command } => state.commands.iter().find(|c| c.id == command).map_or_else(|| self.label(&state.localization), |c| c.label.to_string()),
            Self::BrushPreset { id } => state.library_faces.brush_face(id).map(|f| f.label.clone()).unwrap_or_else(|| self.label(&state.localization)),
            Self::BrushSet { set } => state.library_faces.sets.get(&set).map(|f| f.label.clone()).unwrap_or_else(|| self.label(&state.localization)),
            _ => self.label(&state.localization),
        }
    }
    pub(crate) fn label(self, localization: &Localizer) -> String {
        let id = match self {
            Self::Command { command } => return command.localized_label(localization).to_string(),
            Self::BrushGroup { group } => return group.localized_label(localization).to_string(),
            Self::BrushSet { set } => match set {
                crate::brush_library::SetKey::Builtin(group) => return group.localized_label(localization).to_string(),
                crate::brush_library::SetKey::Own(_) => MessageId::BRUSH_LIBRARY_TITLE,
            },
            Self::BrushPreset { id } => return tools::brush_label_localized(id, localization).map(|s| s.to_string()).unwrap_or_default(),
            Self::Figure {
                shape: FigureShape::Line,
            } => MessageId::TOOL_FIGURES_LINE,
            Self::Figure {
                shape: FigureShape::Rectangle,
            } => MessageId::TOOL_FIGURES_RECTANGLE,
            Self::Figure {
                shape: FigureShape::Ellipse,
            } => MessageId::TOOL_FIGURES_ELLIPSE,
            Self::Figure {
                shape: FigureShape::Path,
            } => MessageId::TOOL_FIGURES_PATH,
            Self::Figure { shape: FigureShape::Polygon } => MessageId::TOOL_FIGURES_POLYGON,
            Self::Figure { shape: FigureShape::Star } => MessageId::TOOL_FIGURES_STAR,
            Self::Balloon { shape } => shape.variant_label_id(),
            Self::Ruler {
                kind: RulerKind::Straight,
            } => MessageId::TOOL_RULERS_STRAIGHT,
            Self::Ruler {
                kind: RulerKind::Radial,
            } => MessageId::TOOL_RULERS_RADIAL,
            Self::Ruler {
                kind: RulerKind::Symmetry,
            } => MessageId::TOOL_RULERS_SYMMETRY,
            Self::Ruler {
                kind: RulerKind::Perspective,
            } => MessageId::TOOL_RULERS_PERSPECTIVE,
            Self::Ruler {
                kind: RulerKind::Ellipse,
            } => MessageId::TOOL_FIGURES_ELLIPSE,
            Self::Gradient {shape}=>match shape {layer_core::GradientShape::Linear=>MessageId::RESOURCES_CHOICE_GRADIENT_FILL_STYLE_LINEAR,
                layer_core::GradientShape::Radial=>MessageId::RESOURCES_CHOICE_GRADIENT_FILL_STYLE_RADIAL,
                layer_core::GradientShape::Reflected=>MessageId::RESOURCES_CHOICE_GRADIENT_FILL_STYLE_REFLECTED},
        };
        localization.text(id).to_string()
    }
    pub(crate) fn active(state: &UiState) -> Option<Self> {
        let tool = state.layer_tools.tool;
        Some(match tool {
            LayerCanvasTool::Figure { shape, .. } => Self::Figure { shape },
            LayerCanvasTool::Balloon => Self::Balloon { shape: state.layer_tools.balloon_shape },
            LayerCanvasTool::Ruler { kind } => Self::Ruler { kind },
            LayerCanvasTool::Gradient {shape}=>Self::Gradient {shape},
            LayerCanvasTool::Paint => command(state.brush.tool.command()),
            _ => command(if let Some(selection) = tool.selection_tool() {
                selection.command()
            } else {
                match tool {
                    LayerCanvasTool::Move => CommandId::Move,
                    LayerCanvasTool::EditPoints => CommandId::EditPoints,
                    LayerCanvasTool::CorrectLine => CommandId::CorrectLine,
                    LayerCanvasTool::Text => CommandId::Text,
                    LayerCanvasTool::Transform => CommandId::ScaleRotate,
                    LayerCanvasTool::Region { fill: true, .. } => CommandId::Fill,
                    LayerCanvasTool::LassoFill => CommandId::LassoFill,
                    LayerCanvasTool::EncloseFill { .. } => CommandId::EncloseFill,
                    LayerCanvasTool::PaintUnfilled {..} => CommandId::PaintUnfilled,
                    LayerCanvasTool::Crop => CommandId::Crop,
                    LayerCanvasTool::Hand => CommandId::Hand,
                    LayerCanvasTool::Zoom => CommandId::Zoom,
                    LayerCanvasTool::RotateView => CommandId::RotateView,
                    _ => return None,
                }
            }),
        })
    }
    fn is_active(self, state: &UiState) -> bool {
        let borrowed_eraser = state.is_borrowed_eraser();
        match self {
            Self::BrushGroup { group } => {
                state.layer_tools.tool == LayerCanvasTool::Paint
                    && !borrowed_eraser
                    && state.library_faces.active_set.map_or_else(
                        || tools::group(state.brush.base) == group,
                        |set| set == crate::brush_library::SetKey::Builtin(group),
                    )
            }
            Self::BrushSet { set } => {
                state.layer_tools.tool == LayerCanvasTool::Paint
                    && !borrowed_eraser
                    && state.library_faces.active_set == Some(set)
            }
            Self::BrushPreset { id } => {
                state.layer_tools.tool == LayerCanvasTool::Paint
                    && !borrowed_eraser
                    && state.brush.preset == id
            }
            _ => Self::active(state) == Some(self),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ToolSlotMemory {
    pub choices: BTreeMap<ToolSlotId, ToolVariant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill_and_shape: Option<ToolVariant>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ruler_parallel: bool,
}
fn value_is_parallel_ruler(value: &serde_json::Value) -> bool {
    value.get("type").and_then(serde_json::Value::as_str) == Some("ruler")
        && value.get("kind").and_then(serde_json::Value::as_str) == Some("parallel")
}
impl<'de> Deserialize<'de> for ToolSlotMemory {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            #[serde(default, deserialize_with = "crate::lenient::map")]
            choices: BTreeMap<ToolSlotId, serde_json::Value>,
            #[serde(default)]
            fill_and_shape: serde_json::Value,
            #[serde(default, deserialize_with = "crate::lenient::or_default")]
            ruler_parallel: bool,
        }
        let raw = Raw::deserialize(deserializer)?;
        let ruler_parallel = raw.ruler_parallel
            || raw.choices.get(&ToolSlotId::Ruler).is_some_and(value_is_parallel_ruler)
            || value_is_parallel_ruler(&raw.fill_and_shape);
        let choices = raw
            .choices
            .into_iter()
            .filter_map(|(slot, value)| serde_json::from_value(value).ok().map(|variant| (slot, variant)))
            .collect();
        let fill_and_shape = serde_json::from_value::<Option<ToolVariant>>(raw.fill_and_shape).ok().flatten();
        Ok(Self { choices, fill_and_shape, ruler_parallel })
    }
}
impl ToolSlotMemory {
    fn get(&self, slot: ToolSlotId) -> Option<ToolVariant> { self.choices.get(&slot).copied() }
    pub(crate) fn remember(&mut self, slot: ToolSlotId, variant: ToolVariant) { self.choices.insert(slot, variant); }
    pub(crate) fn fill_and_shape_choice(&self) -> ToolVariant {
        self.fill_and_shape
            .filter(|v| FILL_AND_SHAPE_SETS.iter().any(|s| s.variants().contains(v)))
            .or_else(|| self.get(ToolSlotId::Fill).filter(|v| ToolSlotId::Fill.variants().contains(v)))
            .unwrap_or(command(CommandId::Fill))
    }
}
impl DockLayout {
    pub(crate) fn tool_groups(&self) -> impl Iterator<Item = (DrawerAnchor, ToolControlGroup)> + '_ {
        let fixed = self.fixed_settings();
        self.panels
            .iter()
            .flat_map(|p| {
                p.tiles().iter().map(move |t| {
                    (
                        DrawerAnchor::Tile {
                            panel: p.id,
                            tile: t.id,
                        },
                        t.control,
                    )
                })
            })
            .chain(self.header.entries().filter_map(|e| match e.item {
                HeaderItem::Tool { control } => Some((DrawerAnchor::Header { id: e.id }, control)),
                _ => None,
            }))
            .filter_map(move |(anchor, control)| {
                match control.tool_group_in(fixed) {
                    Some(group @ (ToolControlGroup::Slot(_) | ToolControlGroup::FillAndShape)) => Some((anchor, group)),
                    _ => None,
                }
            })
    }
    pub(crate) fn anchor_control_in(&self, anchor: DrawerAnchor, preset: WorkspacePreset) -> Option<ToolbarControl> {
        match anchor {
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) } => {
                self.effective_phone_grid(preset)
                    .tiles
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.kind.control())
            }
            DrawerAnchor::Tile { panel, tile } => self
                .panel(panel)
                .ok()?
                .tiles()
                .iter()
                .find(|t| t.id == tile)
                .map(|t| t.control),
            DrawerAnchor::Header { id } => match self.header.entry(id).ok()?.item {
                HeaderItem::Tool { control } => Some(control),
                _ => None,
            },
            _ => None,
        }
    }
    pub fn anchor_control(&self, anchor: DrawerAnchor) -> Option<ToolbarControl> {
        self.anchor_control_in(anchor, WorkspacePreset::Painter)
    }
}
impl UiState {
    pub fn anchor_control(&self, anchor: DrawerAnchor) -> Option<ToolbarControl> {
        self.workspace.layout.anchor_control_in(anchor, self.phone.preset)
    }
    pub(crate) fn slot_variant(&self, slot: ToolSlotId) -> ToolVariant {
        if let Some(active) = slot.active(self) {
            return active;
        }
        let preferred = self.tool_slots.get(slot).and_then(|variant| slot.member_in(variant, &self.library_faces));
        if slot == ToolSlotId::Operation
            && self.layer_tools.vector_editing
            && matches!(preferred, None | Some(ToolVariant::Command { command: CommandId::ScaleRotate }))
        {
            return command(CommandId::Move);
        }
        preferred.unwrap_or(slot.variants()[0])
    }
    fn finish_slot_choice(
        &self,
        variant: ToolVariant,
        resolved: ToolbarControl,
        selected: bool,
        group_label: &str,
    ) -> (ToolChoice, bool, String, ToolbarControl) {
        let (mut choice, _) = customization::tile_copy(self, resolved);
        let tool_label = choice.label.clone();
        choice.label = variant.label_in(self);
        if !matches!(variant, ToolVariant::BrushGroup { .. }) { choice.icon = variant.icon_in(self); }
        choice.selected = selected;
        let command = if let ToolbarControl::Brush { id } = resolved {
            self.library_faces
                .brush_face(id)
                .map_or_else(|| tools::tool(id).command(), |face| face.tool.command())
        } else { variant.command_in(&self.library_faces) };
        let enabled = tool_state(self, ToolbarControl::Command { command }).0;
        let shortcut = self
            .commands
            .iter()
            .find(|c| c.id == command)
            .map(|c| c.shortcut.as_str())
            .unwrap_or("");
        let title = format!("{} · {group_label}", if matches!(resolved, ToolbarControl::Brush { .. }) { &tool_label } else { &choice.label });
        let tooltip = if shortcut.is_empty() {
            title
        } else {
            format!("{title} ({shortcut})")
        };
        (choice, enabled, tooltip, resolved)
    }
    pub(crate) fn resolve_slot(
        &self,
        slot: ToolSlotId,
    ) -> (ToolChoice, bool, String, ToolbarControl) {
        let variant = self.slot_variant(slot);
        let resolved = if matches!(variant, ToolVariant::BrushGroup { .. } | ToolVariant::BrushPreset { .. }) {
            let preset = if slot.active(self) == Some(variant) {
                Some(ToolVariant::BrushPreset { id: self.brush.preset })
            } else {
                self.tool_slots.get(slot)
            };
            preset
                .filter(|preset| slot.member_in(*preset, &self.library_faces) == Some(variant))
                .map_or(variant.control(), |preset| match preset {
                    ToolVariant::BrushPreset { id } => ToolbarControl::Brush {
                        id: self.library_faces.fallback_brush(id).unwrap_or(id),
                    },
                    other => other.control(),
                })
        } else { variant.control() };
        let (mut choice, enabled, tooltip, resolved) = self.finish_slot_choice(
            variant,
            resolved,
            slot.active(self) == Some(variant),
            &slot.label(&self.localization),
        );
        choice.control = ToolbarControl::ToolSlot { slot };
        (choice, enabled, tooltip, resolved)
    }
    pub(crate) fn fill_and_shape_variant(&self) -> ToolVariant {
        FILL_AND_SHAPE_SETS.iter().find_map(|s| s.active(self)).unwrap_or_else(|| self.tool_slots.fill_and_shape_choice())
    }
    pub(crate) fn select_group_variant(&self) -> ToolVariant {
        match self.layer_tools.tool {
            LayerCanvasTool::Move if !self.layer_tools.vector_transform_active => command(CommandId::Move),
            LayerCanvasTool::EditPoints => command(CommandId::EditPoints),
            LayerCanvasTool::CorrectLine => command(CommandId::CorrectLine),
            LayerCanvasTool::Crop => command(CommandId::Crop),
            tool => command(tool.selection_tool().unwrap_or(self.layer_tools.selection_tool).command()),
        }
    }
    pub(crate) fn resolve_group(&self, control: ToolbarControl, fixed_settings: bool) -> Option<(ToolChoice, bool, String, ToolbarControl)> {
        let (mut choice, enabled, tooltip, resolved) = match control.tool_group_in(fixed_settings)? {
            ToolControlGroup::Slot(slot) => self.resolve_slot(slot),
            ToolControlGroup::FillAndShape => {
                let variant = self.fill_and_shape_variant();
                self.finish_slot_choice(variant, variant.control(), ToolControlGroup::FillAndShape.active(self), &self.localization.text(MessageId::BRUSH_LIBRARY_FILL_AND_SHAPE_TITLE))
            }
            ToolControlGroup::Select => {
                let variant = self.select_group_variant();
                let (choice, mut enabled, tooltip, resolved) = self.finish_slot_choice(
                    variant,
                    variant.control(),
                    ToolControlGroup::Select.active(self),
                    &self.localization.text(MessageId::COMMAND_SELECT),
                );
                if choice.selected && !enabled {
                    enabled = tool_state(self, ToolbarControl::Command { command: CommandId::Select }).0;
                }
                (choice, enabled, tooltip, resolved)
            }
            ToolControlGroup::Navigation => {
                let variant = ToolVariant::active(self)
                    .filter(|v| ToolControlGroup::Navigation.contains_in(*v, &self.library_faces))
                    .unwrap_or(command(CommandId::Hand));
                let mut choice = tool_choice_localized(variant.control(), &self.localization);
                choice.selected = variant.is_active(self);
                let command = self.commands.iter().find(|c| c.id == variant.command())?;
                choice.icon = command.resolved_icon().unwrap_or(choice.icon);
                (choice, command.enabled, command.tooltip.clone(), variant.control())
            }
            group @ (ToolControlGroup::Drawing | ToolControlGroup::Sculpt) if matches!(control, ToolbarControl::ToolSlot { .. }) => {
                let id = if group == ToolControlGroup::Drawing { CommandId::DrawingBrush } else { CommandId::Sculpt };
                let resolved = ToolbarControl::Command { command: id };
                let command = self.commands.iter().find(|c| c.id == id)?;
                let mut choice = tool_choice_localized(resolved, &self.localization);
                choice.label = command.label.to_string();
                choice.icon = command.resolved_icon().unwrap_or(choice.icon);
                choice.selected = command.selected;
                (choice, command.enabled, command.tooltip.clone(), resolved)
            }
            _ => return None,
        };
        choice.control = control;
        Some((choice, enabled, tooltip, resolved))
    }
}
impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn group_choices(&self, group: ToolControlGroup, anchor: Option<DrawerAnchor>) -> Vec<(ToolVariant, ToolSetItem)> {
        self.group_choices_from(group, anchor, |id| std::borrow::Cow::Owned(self.command(id)))
    }
    fn choice_item<'s>(
        &'s self,
        variant: ToolVariant,
        anchor: Option<DrawerAnchor>,
        command: &impl Fn(CommandId) -> std::borrow::Cow<'s, CommandState>,
    ) -> ToolSetItem {
        let command = command(variant.command_in(&self.state.library_faces));
        let disabled_reason = if command.enabled {
            self.path_brush_refusal(&self.variant_action(variant))
        } else {
            command.disabled_reason.clone()
        };
        ToolSetItem {
            enabled: command.enabled,
            disabled_reason,
            tooltip: None,
            label: variant.label_in(&self.state).into(),
            icon: variant.icon_in(&self.state),
            action: anchor.map_or_else(
                || self.variant_action(variant),
                |anchor| UiAction::ChooseToolVariant { anchor, variant },
            ),
            tap_action: None,
            selected: variant.is_active(&self.state),
            preview: if let ToolVariant::BrushPreset { id } = variant { Some(id) } else { None },
            changed: matches!(variant, ToolVariant::BrushPreset { id } if self.tools.has_changes(id)),
        }
    }
    fn group_choices_from<'s>(&'s self, group: ToolControlGroup, anchor: Option<DrawerAnchor>,
        command: impl Fn(CommandId) -> std::borrow::Cow<'s, CommandState>) -> Vec<(ToolVariant, ToolSetItem)> {
        group
            .variants_in(&self.state.library_faces)
            .into_iter()
            .filter(|v| v.command_in(&self.state.library_faces).available_on(self.state.platform))
            .map(|variant| (variant, self.choice_item(variant, anchor, &command)))
            .collect()
    }

    fn active_tool_group(&self) -> Option<(ToolControlGroup, Option<DrawerAnchor>)> {
        let layout = &self.state.workspace.layout;
        let origin = self.tool_origin.and_then(|(anchor, group)| {
            let anchor = if let DrawerAnchor::Tile { tile, .. } = anchor {
                layout.panels.iter().find_map(|panel| panel.tiles().iter().any(|t| t.id == tile)
                    .then_some(DrawerAnchor::Tile { panel: panel.id, tile }))?
            } else { anchor };
            Some((anchor, group))
        });
        if let Some((anchor, group)) = origin
            && self.state.anchor_control(anchor).and_then(|c| c.tool_group_in(layout.fixed_settings_at(anchor))) == Some(group)
            && group.active(&self.state) {
            return Some((group, Some(anchor)));
        }
        if self.phone_layout().is_some()
            && let Some((anchor, group)) = self
                .state
                .effective_phone_grid()
                .tiles
                .iter()
                .filter_map(|t| {
                    let anchor = DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(t.id) };
                    t.kind.control()?.tool_group_in(layout.fixed_settings_at(anchor)).map(|g| (anchor, g))
                })
                .find(|(_, group)| group.active(&self.state))
        {
            return Some((group, Some(anchor)));
        }
        if let Some((anchor, group)) = layout.tool_groups().find(|(_, group)| group.active(&self.state)) {
            return Some((group, Some(anchor)));
        }
        let group = if self.layer_interaction.tool.selection_tool().is_some() {
            ToolControlGroup::Selection
        } else if matches!(self.layer_interaction.tool, LayerCanvasTool::LassoFill | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::PaintUnfilled {..}) {
            ToolControlGroup::Slot(ToolSlotId::Fill)
        } else if self.layer_interaction.tool == LayerCanvasTool::Transform {
            ToolControlGroup::Slot(ToolSlotId::Operation)
        } else {
            ToolVariant::active(&self.state)?.control().tool_group()?
        };
        Some((group, None))
    }

    fn group_tool_set(&self, group: ToolControlGroup, anchor: Option<DrawerAnchor>) -> ToolSetView {
        let mut view = self.mark_path_brushes(tools::view_in(
            &self.state.brush,
            self.layer_interaction.tool,
            &self.tools,
            &self.state.library_faces.resolved,
            true,
            self.localization(),
        ));
        if view.groups.len() == 1 { view.groups.clear(); }
        if group == ToolControlGroup::Select {
            return self.group_tool_set(ToolControlGroup::Selection, anchor);
        }
        if matches!(group, ToolControlGroup::Drawing | ToolControlGroup::Sculpt | ToolControlGroup::FillAndShape) { return view; }
        let choices_with_variants = self.group_choices(group, anchor);
        let opens_set = choices_with_variants.iter().any(|(variant, _)| variant.opens_set());
        let choices: Vec<_> = choices_with_variants.into_iter().map(|(_, item)| item).collect();
        match group {
            ToolControlGroup::Slot(_) if !opens_set => { view.groups.clear(); view.subtools = choices; },
            ToolControlGroup::Slot(slot) => {
                if self.layer_interaction.tool == LayerCanvasTool::Paint {
                    view.groups.retain(|item| !match item.action {
                        UiAction::SelectToolGroup { group } => slot.member_in(ToolVariant::BrushGroup { group }, &self.state.library_faces).is_some(),
                        UiAction::SelectLibrarySet { set } => slot.member_in(ToolVariant::BrushSet { set }, &self.state.library_faces).is_some(),
                        _ => false,
                    });
                    view.subtools.splice(0..0, std::mem::take(&mut view.groups));
                } else if self.layer_interaction.tool.selection_tool().is_some() {
                    view.subtools.clear();
                }
                view.groups = choices;
            },
            ToolControlGroup::Selection | ToolControlGroup::Navigation => { view.groups.clear(); view.subtools = choices; },
            ToolControlGroup::Brush(tool) => {
                if view.groups.is_empty() {
                    if tools::is_retouching(tool) {
                        view.subtools.retain(|item| match item.action {
                            UiAction::SelectBrush { id } => self.state.library_faces.brush_face(id).is_some_and(|face| face.tool == tool),
                            _ => true,
                        });
                    }
                    if let Some(anchor) = anchor {
                        for item in &mut view.subtools {
                            if let UiAction::SelectBrush { id } = item.action {
                                item.action = UiAction::ChooseToolVariant {
                                    anchor,
                                    variant: ToolVariant::BrushPreset { id },
                                };
                            }
                        }
                    }
                    if view.subtools.len() <= 1 {
                        view.subtools.clear();
                    }
                }
            },
            ToolControlGroup::Drawing | ToolControlGroup::Sculpt | ToolControlGroup::FillAndShape | ToolControlGroup::Select => (),
        }
        view
    }

    fn paint_pen_vector_row(&self) -> Option<ToolSetItem> {
        if self.layer_interaction.tool != LayerCanvasTool::Paint
            || self.state.brush.tool != Tool::Pen
            || self.painter_vector_layer().is_some()
            || self.selection_masks.target().is_some()
            || self.finger.object.as_ref().is_some_and(|h| h.selection_mask.is_some())
        {
            return None;
        }
        let doc = self.engine.document();
        let occ = self.finger.object.as_ref().and_then(|h| h.working.occurrence).or(doc.working.occurrence);
        let editing_paint = occ.is_some_and(|h| doc.scene().paint_source(h).is_some());
        if !editing_paint { return None; }
        let state = self.command(CommandId::NewVectorLayer);
        Some(ToolSetItem {
            enabled: state.enabled,
            disabled_reason: state.disabled_reason,
            tooltip: None,
            label: state.label,
            icon: state.icon.unwrap_or("add-vector-layer"),
            action: UiAction::Invoke { command: CommandId::NewVectorLayer },
            tap_action: None,
            selected: false,
            preview: None,
            changed: false,
        })
    }

    pub(super) fn current_tool_set(&self) -> ToolSetView {
        let Some((group, anchor)) = self.active_tool_group() else {
            let mut view = self.mark_path_brushes(tools::view_in(
                &self.state.brush,
                self.layer_interaction.tool,
                &self.tools,
                &self.state.library_faces.resolved,
                true,
                self.localization(),
            ));
            self.fold_path_brushes(&mut view);
            view.subtools.splice(0..0, self.vector_eraser_modes());
            view.subtools.extend(self.paint_pen_vector_row());
            return view;
        };
        let mut view = self.group_tool_set(group, anchor);
        self.fold_path_brushes(&mut view);
        if matches!(group, ToolControlGroup::Selection | ToolControlGroup::Select) {
            view.subtools.splice(0..0, self.vector_path_tools());
        }
        view.subtools.splice(0..0, self.vector_eraser_modes());
        view.subtools.extend(self.paint_pen_vector_row());
        view
    }

    pub(crate) fn variant_action(&self, variant: ToolVariant) -> UiAction {
        match variant {
            ToolVariant::Command { command } => UiAction::Invoke { command },
            ToolVariant::BrushGroup { group } => UiAction::SelectBrushSet { group },
            ToolVariant::BrushSet { set } => UiAction::SelectLibrarySet { set },
            ToolVariant::BrushPreset { id } => UiAction::SelectBrush { id },
            ToolVariant::Figure { shape } => UiAction::Layer {
                action: LayerAction::Tool {
                    tool: LayerCanvasTool::Figure {
                        shape,
                        paint: if shape == FigureShape::Line {
                            FigurePaint::Outline
                        } else {
                            self.layer_interaction.figure.1
                        },
                    },
                },
            },
            ToolVariant::Balloon { shape } => UiAction::Balloon { action: BalloonAction::SetShape { shape } },
            ToolVariant::Ruler { kind } => UiAction::Layer {
                action: LayerAction::Tool {
                    tool: LayerCanvasTool::Ruler { kind },
                },
            },
            ToolVariant::Gradient {shape}=>UiAction::Layer {action:LayerAction::Tool {tool:LayerCanvasTool::Gradient {shape}}},
        }
    }
    pub(crate) fn tool_variants_menu(&self, anchor: DrawerAnchor) -> Result<ContextMenu, String> {
        let Some(control) = self.state.anchor_control(anchor)
        else {
            return Err(self
                .localization()
                .text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)
                .to_string());
        };
        if control.opens_menu() { return Ok(self.one_finger_drag_menu()); }
        let Some(group) = control
            .tool_group_in(self.state.workspace.layout.fixed_settings_at(anchor))
            .filter(|group| matches!(group, ToolControlGroup::Select) || control.has_variants())
        else {
            return Err(self
                .localization()
                .text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)
                .to_string());
        };
        let remembered = self.group_variant(group);
        let menu_item = |variant: ToolVariant, choice: ToolSetItem| {
            let mut item = ContextMenuItem::command(choice.label.to_string(), choice.action)
                .radio(remembered == variant);
            item.icon = Some(choice.icon.into());
            item.enabled = choice.enabled;
            if let Some(reason) = choice.disabled_reason {
                item.hint = reason.to_string();
            }
            item
        };
        let sections = if group == ToolControlGroup::Select {
            select_sections(self.editing_vector_layer().is_some())
                .iter()
                .map(|section| {
                    section
                        .iter()
                        .copied()
                        .filter(|id| id.available_on(self.state.platform))
                        .map(|id| {
                            let variant = command(id);
                            let choice = self.choice_item(variant, Some(anchor), &|id| self.published_command(id));
                            menu_item(variant, choice)
                        })
                        .collect::<Vec<_>>()
                })
                .filter(|section| !section.is_empty())
                .collect()
        } else {
            vec![
                self.group_choices_from(group, Some(anchor), |id| self.published_command(id))
                    .into_iter()
                    .map(|(variant, choice)| menu_item(variant, choice))
                    .collect(),
            ]
        };
        Ok(ContextMenu {
            title: match group {
                ToolControlGroup::Slot(slot) => slot.label(self.localization()),
                ToolControlGroup::FillAndShape => self.localization().text(MessageId::BRUSH_LIBRARY_FILL_AND_SHAPE_TITLE).to_string(),
                ToolControlGroup::Select => self.localization().text(MessageId::COMMAND_SELECT).to_string(),
                _ => tool_choice_localized(control, self.localization()).label,
            },
            sections,
        })
    }
    pub(super) fn group_variant(&self, group: ToolControlGroup) -> ToolVariant {
        let resolved = &self.state.library_faces.resolved;
        let id = match group {
            ToolControlGroup::Slot(slot) => return self.state.slot_variant(slot),
            ToolControlGroup::FillAndShape => return self.state.fill_and_shape_variant(),
            ToolControlGroup::Select => return self.state.select_group_variant(),
            ToolControlGroup::Navigation => return ToolVariant::active(&self.state).filter(|v| group.contains_in(*v, &self.state.library_faces)).unwrap_or(command(CommandId::Hand)),
            ToolControlGroup::Selection => return command(self.selection_tools.options.tool.command()),
            ToolControlGroup::Brush(Tool::Eraser) if self.fixed_settings_presented() => return command(CommandId::Eraser),
            ToolControlGroup::Brush(tool) => self.tools.command_preset_in(resolved, tool.command(), &self.state.brush, self.layer_interaction.tool).unwrap(),
            ToolControlGroup::Drawing => self.tools.command_preset_in(resolved, CommandId::DrawingBrush, &self.state.brush, self.layer_interaction.tool).unwrap(),
            ToolControlGroup::Sculpt => self.tools.command_preset_in(resolved, CommandId::Sculpt, &self.state.brush, self.layer_interaction.tool).unwrap(),
        };
        if let Some(set) = resolved.set_of(id) {
            let variant = match set {
                crate::brush_library::SetKey::Builtin(g) => ToolVariant::BrushGroup { group: g },
                crate::brush_library::SetKey::Own(_) => ToolVariant::BrushSet { set },
            };
            if group.contains_in(variant, &self.state.library_faces) {
                return variant;
            }
        }
        ToolVariant::BrushPreset { id }
    }
    pub(crate) fn remember_tool_slots(&mut self) -> crate::session_gate::GateResult<()> {
        if self.temporary_tool()
            || self.layer_interaction.tool.picks_color()
        {
            return Ok(());
        }
        let mut updates = Vec::new();
        for slot in ToolSlotId::ALL {
            if let Some(variant) = slot.active(&self.state) {
                let variant = if self.layer_interaction.tool == LayerCanvasTool::Paint
                    && matches!(variant, ToolVariant::BrushGroup { .. } | ToolVariant::BrushPreset { .. })
                {
                    ToolVariant::BrushPreset { id: self.state.brush.preset }
                } else { variant };
                updates.push((slot, variant));
            }
        }
        let fill_shape = FILL_AND_SHAPE_SETS.iter().find_map(|s| s.active(&self.state));
        if !updates.is_empty() || fill_shape.is_some() {
            self.mutate_session(|m| {
                for (slot, variant) in updates {
                    m.tool_slots.remember(slot, variant);
                }
                if let Some(variant) = fill_shape {
                    m.tool_slots.fill_and_shape = Some(variant);
                }
            })?;
        }
        Ok(())
    }
    pub(super) fn fill_and_shape_active_set(&self) -> ToolSlotId {
        FILL_AND_SHAPE_SETS.into_iter().find(|s| s.active(&self.state).is_some()).unwrap_or(ToolSlotId::Fill)
    }
    pub(super) fn is_fill_and_shape_set(slot: ToolSlotId) -> bool { FILL_AND_SHAPE_SETS.contains(&slot) }
    pub(super) fn filter_active_category(&self) -> Option<Arc<str>> {
        self.filter_trial
            .as_ref()
            .and_then(|trial| self.effect_catalog.get(trial.program_id()))
            .map(|entry| entry.category.clone())
            .or_else(|| self.effect_catalog.categories().first().map(|c| c.id.clone()))
    }
    pub(super) fn build_drawer_picker_view(&self, picker: DrawerPicker, anchor: DrawerAnchor) -> DrawerPickerView {
        let l = &self.state.localization;
        if picker == DrawerPicker::Select {
            let mut rows = Vec::new();
            for (section, commands) in select_sections(self.editing_vector_layer().is_some()).iter().enumerate() {
                for &id in *commands {
                    if !id.available_on(self.state.platform) {
                        continue;
                    }
                    let variant = command(id);
                    let item = self.choice_item(variant, Some(anchor), &|id| std::borrow::Cow::Owned(self.command(id)));
                    rows.push(DrawerPickerRow {
                        key: DrawerPickerRowKey::Tool { variant },
                        location: None,
                        section: section as u8,
                        favorite: None,
                        item,
                    });
                }
            }
            let title = l.text(MessageId::COMMAND_SELECT);
            return DrawerPickerView {
                picker,
                title: title.clone(),
                source: DrawerPickerSource::List,
                set_title: title,
                sets: Vec::new(),
                rows,
                search_query: String::new(),
                note: None,
                sample: 0,
            };
        }
        if picker == DrawerPicker::Fonts { return self.fonts_view(); }
        if picker == DrawerPicker::Filters {
            let state = self.drawer_pickers.get(&picker);
            let active_cat = state
                .and_then(|s| match &s.set {
                    Some(DrawerPickerSetKey::FilterCategory { category })
                        if self.effect_catalog.categories().iter().any(|c| c.id == *category) => Some(category.clone()),
                    _ => None,
                })
                .or_else(|| self.filter_active_category())
                .unwrap_or_else(|| Arc::from(""));
            let query = state.map_or("", |s| s.query.as_str());
            let needle = crate::search::normalize(query);
            let searching = !needle.is_empty();
            let active_program = self.filter_trial.as_ref().map(|t| t.program_id());
            let enabled = !self.workspace_read_only()
                && !self.workspace_transition
                && !self.rendering_suspended
                && self.selection_masks.target().is_none();
            let disabled_reason = (!enabled).then(|| {
                l.text(if self.selection_masks.target().is_some() {
                    MessageId::RESOURCES_ERROR_ARTWORK_REQUIRED
                } else {
                    MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET
                })
            });
            let mut sets = Vec::with_capacity(self.effect_catalog.categories().len());
            let mut active_label = l.text(MessageId::WORKSPACE_PANEL_ADJUSTMENTS);
            for cat in self.effect_catalog.categories() {
                let label = effects::resource_label(&cat.label, l);
                let count = self.effect_catalog.filters().iter().filter(|f| f.category == cat.id).count();
                let selected = !searching && cat.id == active_cat;
                if cat.id == active_cat {
                    active_label = label.clone();
                }
                sets.push(DrawerPickerSet {
                    key: DrawerPickerSetKey::FilterCategory { category: cat.id.clone() },
                    label,
                    icon: effects::category_icon(&cat.id),
                    count,
                    selected,
                    start: DrawerPickerSetStart::Joined,
                });
            }
            let filter_state = FilterPickerState {
                category: (!searching && !active_cat.is_empty()).then(|| active_cat.clone()),
                search: searching.then(|| query.to_string()),
                ..Default::default()
            };
            let rows = effects::catalog(&self.effect_catalog, &filter_state, l)
                .into_iter()
                .map(|choice| DrawerPickerRow {
                    key: DrawerPickerRowKey::Filter { id: choice.id.clone() },
                    location: searching.then(|| choice.category_label.to_string()),
                    section: 0,
                    favorite: None,
                    item: ToolSetItem {
                        label: choice.label,
                        icon: choice.category_icon,
                        action: choice.action,
                        tap_action: None,
                        selected: active_program == Some(choice.id.as_ref()),
                        enabled,
                        disabled_reason: disabled_reason.clone(),
                        tooltip: Some(choice.tooltip.into()),
                        preview: None,
                        changed: false,
                    },
                })
                .collect();
            return DrawerPickerView {
                picker,
                title: l.text(MessageId::WORKSPACE_PANEL_ADJUSTMENTS),
                source: if searching {
                    DrawerPickerSource::Search
                } else {
                    DrawerPickerSource::Set { key: DrawerPickerSetKey::FilterCategory { category: active_cat } }
                },
                set_title: if searching { l.text(MessageId::WORKSPACE_PICKER_SEARCH_HINT) } else { active_label },
                sets,
                rows,
                search_query: query.to_string(),
                note: None,
                sample: 0,
            };
        }
        let state = self.drawer_pickers.get(&picker);
        let active_set = state
            .and_then(|s| match s.set {
                Some(DrawerPickerSetKey::Slot { slot }) if Self::is_fill_and_shape_set(slot) => Some(slot),
                _ => None,
            })
            .unwrap_or_else(|| self.fill_and_shape_active_set());
        let query = state.map_or("", |s| s.query.as_str());
        let needle = query.trim().to_lowercase();
        let searching = !needle.is_empty();
        let set_meta = |slot: ToolSlotId| match slot {
            ToolSlotId::Fill => (l.text(MessageId::COMMAND_FILL), "fill"),
            ToolSlotId::Gradient => (l.text(MessageId::COMMAND_GRADIENT), "gradient"),
            ToolSlotId::Figure => (l.text(MessageId::TOOL_PICKER_SET_SHAPE), "figure"),
            ToolSlotId::Text => (l.text(MessageId::COMMAND_TEXT), "text"),
            _ => (l.text(MessageId::COMMAND_RULER), "ruler"),
        };
        let english = searching.then(|| Localizer::shared(UiLanguage::English));
        let matches_variant = |variant: ToolVariant, item_label: &str| {
            if item_label.to_lowercase().contains(&needle) { return true; }
            let Some(en) = english.as_ref() else { return false };
            if variant.label(en).to_lowercase().contains(&needle) { return true; }
            match variant {
                ToolVariant::Balloon { .. } => [
                    l.text(MessageId::COMMAND_BALLOON),
                    en.text(MessageId::COMMAND_BALLOON),
                    l.text(MessageId::COMMANDS_ALIAS_BALLOON),
                    en.text(MessageId::COMMANDS_ALIAS_BALLOON),
                ].iter().any(|s| s.to_lowercase().contains(&needle)),
                ToolVariant::Command { command: CommandId::Text } => [
                    l.text(MessageId::COMMANDS_ALIAS_TEXT),
                    en.text(MessageId::COMMANDS_ALIAS_TEXT),
                ].iter().any(|s| s.to_lowercase().contains(&needle)),
                _ => false,
            }
        };
        let mut sets = Vec::with_capacity(FILL_AND_SHAPE_SETS.len());
        let mut rows = Vec::new();
        for slot in FILL_AND_SHAPE_SETS {
            let (label, icon) = set_meta(slot);
            let choices = self.group_choices(ToolControlGroup::Slot(slot), Some(anchor));
            sets.push(DrawerPickerSet {
                key: DrawerPickerSetKey::Slot { slot },
                label: label.clone(),
                icon,
                count: choices.len(),
                selected: !searching && slot == active_set,
                start: DrawerPickerSetStart::Joined,
            });
            let set_hit = searching
                && (label.to_lowercase().contains(&needle)
                    || english.as_ref().is_some_and(|en| slot.label(en).to_lowercase().contains(&needle)));
            if searching || slot == active_set {
                for (variant, item) in choices {
                    if !searching || set_hit || matches_variant(variant, &item.label) {
                        rows.push(DrawerPickerRow {
                            key: DrawerPickerRowKey::Tool { variant },
                            location: searching.then(|| label.to_string()),
                            section: 0,
                            favorite: None,
                            item,
                        });
                    }
                }
            }
        }
        DrawerPickerView {
            picker,
            title: l.text(MessageId::BRUSH_LIBRARY_FILL_AND_SHAPE_TITLE),
            source: if searching {
                DrawerPickerSource::Search
            } else {
                DrawerPickerSource::Set { key: DrawerPickerSetKey::Slot { slot: active_set } }
            },
            set_title: if searching { l.text(MessageId::WORKSPACE_PICKER_SEARCH_HINT) } else { set_meta(active_set).0 },
            sets,
            rows,
            search_query: query.to_string(),
            note: None,
            sample: 0,
        }
    }
    pub(crate) fn update_slot_drawer(&mut self) -> bool {
        let Some(drawer) = self.state.customization.drawer.as_ref() else {
            return false;
        };
        let anchor = drawer.anchor;
        let control = self.state.anchor_control(anchor);
        let active = ToolVariant::active(&self.state);
        let fixed = self.state.workspace.layout.fixed_settings_at(anchor);
        let slot = match control {
            Some(ToolbarControl::ToolOptions { .. }) => self.active_tool_group().and_then(|(group, origin)| {
                if let ToolControlGroup::Slot(slot) = group { origin.map(|origin| (origin, slot)) } else { None }
            }),
            Some(control) => {
                if let Some(picker) = control.drawer_picker_in(fixed) {
                    let active = match picker {
                        DrawerPicker::Brush { family } => ToolControlGroup::for_brush_family(family).active(&self.state),
                        DrawerPicker::FillAndShape | DrawerPicker::Select => {
                            control.tool_group_in(fixed).is_none_or(|g| g.active(&self.state))
                        }
                        DrawerPicker::Filters | DrawerPicker::Fonts => true,
                    };
                    if !active {
                        if !self.interaction.applying_hold && self.interaction.hold_base.is_none() {
                            self.state.customization.drawer = None;
                            return true;
                        }
                        return false;
                    }
                    let drawer = self.state.customization.drawer.as_mut().unwrap();
                    if drawer.picker != Some(picker) || !drawer.columns.is_empty() || drawer.tool_set.is_some() || drawer.sets_column {
                        drawer.picker = Some(picker);
                        drawer.columns.clear();
                        drawer.tool_set = None;
                        drawer.sets_column = false;
                        return true;
                    }
                    return false;
                }
                match control.tool_group_in(fixed) {
                    Some(ToolControlGroup::Slot(slot)) => Some((anchor, slot)),
                    Some(group) => {
                        if !group.active(&self.state) {
                            if !self.interaction.applying_hold && self.interaction.hold_base.is_none() {
                                self.state.customization.drawer = None;
                                return true;
                            }
                            return false;
                        }
                        let mut columns = control.drawer_columns().unwrap();
                        if matches!(group, ToolControlGroup::Brush(_)) {
                            let choices = self.current_tool_set();
                            if choices.groups.len() + choices.subtools.len() <= 1 {
                                columns.retain(|column| !column.iter().all(|panel| matches!(panel, Panel::Tools | Panel::Brushes)));
                            }
                        }
                        let (columns, tool_set, sets_column) = self.phone_tool_drawer(anchor, Some(group), columns, None);
                        let drawer = self.state.customization.drawer.as_mut().unwrap();
                        if drawer.columns != columns || drawer.tool_set != tool_set || drawer.sets_column != sets_column {
                            drawer.columns = columns;
                            drawer.tool_set = tool_set;
                            drawer.sets_column = sets_column;
                            return true;
                        }
                        return false;
                    },
                    _ => return false,
                }
            }
            _ => return false,
        };
        let (group, columns, tool_set) = if let Some((origin, slot)) = slot {
            if slot.active(&self.state).is_none() {
                if !self.interaction.applying_hold && self.interaction.hold_base.is_none() {
                    self.state.customization.drawer = None;
                    return true;
                }
                return false;
            }
            let mut view = self.group_tool_set(ToolControlGroup::Slot(slot), Some(origin));
            self.attach_brush_edit(&mut view);
            (
                Some(ToolControlGroup::Slot(slot)),
                ToolbarControl::ToolSlot { slot }.drawer_columns().unwrap(),
                Some(view),
            )
        } else {
            let control = if self.state.layer_tools.tool.picks_color() {
                ToolbarControl::ColorPicker
            } else if let Some(variant) = active {
                variant.control()
            } else {
                return false;
            };
            let Some(columns) = control.drawer_columns_in(fixed) else {
                return false;
            };
            (control.tool_group(), columns, None)
        };
        let (columns, tool_set, sets_column) = self.phone_tool_drawer(anchor, group, columns, tool_set);
        let drawer = self.state.customization.drawer.as_mut().unwrap();
        if drawer.columns != columns || drawer.tool_set != tool_set || drawer.sets_column != sets_column {
            drawer.columns = columns;
            drawer.tool_set = tool_set;
            drawer.sets_column = sets_column;
            true
        } else {
            false
        }
    }
    fn phone_tool_drawer(&self, anchor: DrawerAnchor, group: Option<ToolControlGroup>, columns: Vec<Vec<Panel>>,
        tool_set: Option<ToolSetView>) -> (Vec<Vec<Panel>>, Option<ToolSetView>, bool) {
        let columns = ContentDrawer::presented_columns_in(columns, self.state.workspace.layout.fixed_settings_at(anchor));
        if !matches!(anchor, DrawerAnchor::Phone { .. }) || self.phone_layout().is_none() {
            return (columns, tool_set, false);
        }
        if !matches!(group, Some(ToolControlGroup::Slot(_)))
            || tool_set.as_ref().is_none_or(|view| view.groups.len() < 2 || view.subtools.is_empty())
        {
            return (columns, tool_set, false);
        }
        (vec![vec![Panel::BrushSets], vec![Panel::Tools]], tool_set, true)
    }
    pub(crate) fn slot_drawer_matches(&self) -> bool {
        self.state.customization.drawer.as_ref().is_some_and(|d| {
            if d.closes_on_selection() {
                return false;
            }
            if let Some(picker) = d.picker {
                return picker.tool_group().is_some_and(|group| group.active(&self.state));
            }
            match self.state.anchor_control(d.anchor) {
                Some(ToolbarControl::ToolOptions { .. }) => true,
                Some(control) if control.picks_color() => self.layer_interaction.tool.picks_color(),
                Some(control) => control.tool_group_in(self.state.workspace.layout.fixed_settings_at(d.anchor)).is_some_and(|g| g.active(&self.state)),
                _ => false,
            }
        })
    }
    fn show_tool_slot_drawer(&mut self, previous: DrawerAnchor, anchor: DrawerAnchor) {
        let Some(control) = self.state.anchor_control(anchor) else { return; };
        if !control.has_drawer_in(self.state.workspace.layout.fixed_settings_at(anchor)) { return; }
        let anchor = if matches!(
            self.state.anchor_control(previous),
            Some(ToolbarControl::ToolOptions { .. })
        ) {
            previous
        } else {
            anchor
        };
        let Ok(drawer) = ContentDrawer::for_control_in(control, anchor, self.state.workspace.layout.fixed_settings_at(anchor)) else { return; };
        self.state.customization.drawer = Some(drawer);
        if self.layer_interaction.tool.selection_tool().is_some() { self.refresh_tools(); }
        self.update_slot_drawer();
    }
    pub(crate) fn finish_tool_slot_request(&mut self, previous: LayerCanvasTool) -> bool {
        let changed = self.layer_interaction.tool != previous;
        if changed {
            if let Err(crate::session_gate::GateError::Deferred) = self.remember_tool_slots() {
                self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::RememberToolSlots);
            }
            if let Some((old, anchor, variant)) = self.pending_tool_drawer.take()
                && variant.is_active(&self.state)
                && self
                    .state
                    .customization
                    .drawer
                    .as_ref()
                    .is_some_and(|d| d.anchor == old)
                && self.state.anchor_control(anchor).and_then(|c| c.tool_group_in(self.state.workspace.layout.fixed_settings_at(anchor))).is_some_and(|g| g.contains_in(variant, &self.state.library_faces))
            {
                if self.closes_drawer_on_variant(old, variant) {
                    self.state.customization.drawer = None;
                } else {
                    self.show_tool_slot_drawer(old, anchor);
                }
                return true;
            }
        }
        if !self.content_bounds.busy() {
            self.pending_tool_drawer = None;
        }
        changed && self.update_slot_drawer()
    }
    pub(crate) fn live_tool_group(&self, anchor: DrawerAnchor) -> Option<ToolControlGroup> {
        self.state.anchor_control(anchor)
            .and_then(|c| c.tool_group_in(self.state.workspace.layout.fixed_settings_at(anchor)))
            .or_else(|| {
                (anchor == DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Sheet })
                    .then(|| self.state.customization.drawer.as_ref()?.picker?.tool_group())
                    .flatten()
            })
    }
    fn closes_drawer_on_variant(&self, anchor: DrawerAnchor, variant: ToolVariant) -> bool {
        matches!(variant, ToolVariant::Ruler { .. })
            && (matches!(anchor, DrawerAnchor::Phone { .. })
                || self.state.workspace.layout.fixed_settings_at(anchor))
    }
    pub(crate) fn choose_tool_variant(
        &mut self,
        anchor: DrawerAnchor,
        variant: ToolVariant,
    ) -> crate::session_gate::GateResult<UiChange> {
        let Some(group) = self.live_tool_group(anchor) else {
            return Err(self
                .localization()
                .text(MessageId::WORKSPACE_REFUSAL_CUSTOMIZATION_THE_TARGET_TOOL_NO_LONGER_EXISTS)
                .to_string()
                .into());
        };
        let valid = if group == ToolControlGroup::Select {
            select_sections(self.editing_vector_layer().is_some())
                .iter()
                .flat_map(|section| section.iter().copied())
                .any(|id| command(id) == variant)
        } else {
            group.contains_in(variant, &self.state.library_faces)
        };
        if !valid {
            return Err(self
                .localization()
                .text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)
                .to_string()
                .into());
        }
        let command = variant.command_in(&self.state.library_faces);
        if let Some(reason) = self.command_disabled_reason(command) {
            return Err(reason.into());
        }
        let open = self
            .state
            .customization
            .drawer
            .as_ref()
            .filter(|d| !matches!(d.anchor, DrawerAnchor::Column { .. }))
            .map(|d| d.anchor);
        let previous = self.tool_origin.replace((anchor, group));
        let action = self.recall_action(self.variant_action(variant));
        let change = match self.dispatch(action) {
            Ok(change) => change,
            Err(error) => { self.tool_origin = previous; return Err(error.into()); },
        };
        let activated = variant.is_active(&self.state)
            || matches!(group, ToolControlGroup::Slot(slot) if slot.active(&self.state).is_some());
        let mut closed_drawer = false;
        if activated {
            self.remember_tool_slots()?;
            if let Some(old) = open {
                if self.closes_drawer_on_variant(old, variant) {
                    self.state.customization.drawer = None;
                    closed_drawer = true;
                } else {
                    self.show_tool_slot_drawer(old, anchor);
                }
            }
        } else if self.content_bounds.busy() {
            self.pending_tool_drawer = open.map(|old| (old, anchor, variant));
        }
        Ok(change.merged(self.changed(
            regions::COMMANDS
                | regions::BRUSH
                | if closed_drawer {
                    regions::CUSTOMIZATION | regions::LAYOUT
                } else if open.is_some() {
                    regions::CUSTOMIZATION
                } else {
                    0
                },
            false,
        )))
    }
    pub(crate) fn group_activation(&self, group: ToolControlGroup) -> ToolVariant {
        let variant = self.group_variant(group);
        match group {
            ToolControlGroup::Slot(slot) => self
                .state
                .tool_slots
                .get(slot)
                .and_then(|saved| {
                    if slot.member_in(saved, &self.state.library_faces) != Some(variant) {
                        return None;
                    }
                    match saved {
                        ToolVariant::BrushPreset { id } => self
                            .state
                            .library_faces
                            .fallback_brush(id)
                            .map(|id| ToolVariant::BrushPreset { id }),
                        _ => None,
                    }
                })
                .unwrap_or(variant),
            _ => variant,
        }
    }
    pub(crate) fn activate_tool_group(
        &mut self,
        group: ToolControlGroup,
        anchor: DrawerAnchor,
    ) -> crate::session_gate::GateResult<UiChange> {
        if self.state.layer_tools.tool.picks_color() {
            return Ok(self.dispatch(UiAction::Invoke {
                command: CommandId::Eyedropper,
            })?);
        }
        let variant = self.group_variant(group);
        let activation = self.group_activation(group);
        let selected = match group {
            ToolControlGroup::Slot(slot) => slot.active(&self.state) == Some(variant),
            ToolControlGroup::FillAndShape | ToolControlGroup::Select => group.active(&self.state),
            _ => variant.is_active(&self.state),
        };
        let command = if selected && group == ToolControlGroup::Select {
            CommandId::Select
        } else {
            activation.command_in(&self.state.library_faces)
        };
        if let Some(reason) = self.command_disabled_reason(command) {
            return Err(reason.into());
        }
        let open = self.state.customization.drawer.as_ref().map(|d| d.anchor);
        if !selected {
            return self.choose_tool_variant(anchor, activation);
        }
        self.tool_origin = Some((anchor, group));
        self.refresh_tools();
        let control = self.state.anchor_control(anchor).ok_or("Not a tool origin")?;
        let mut change = self.toggle_anchor_drawer(control, anchor)?;
        change.regions |= regions::BRUSH;
        if open != Some(anchor) && self.update_slot_drawer() {
            change.regions |= regions::CUSTOMIZATION;
        }
        Ok(change)
    }
}
