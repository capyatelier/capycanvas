//! Semantic commands and command search. Catalog entries are projections of the
//! existing command/menu/tool schemas; execution always returns to dispatch.
use super::*;

pub(super) fn document_action(command: CommandId) -> bool {
    matches!(command,
        CommandId::SdrRendition | CommandId::PreviewSdr | CommandId::SoftProofSetup | CommandId::SoftProof | CommandId::RepairSourceProfile
        | CommandId::RasterizeSource | CommandId::AssignProfile | CommandId::ConvertColorSpace | CommandId::ChangeBitDepth | CommandId::ImportImage
        | CommandId::PasteImage | CommandId::PasteAsNewImage | CommandId::PasteInPlace | CommandId::PasteAtView | CommandId::PasteAtCursor
        | CommandId::PasteInto | CommandId::Copy | CommandId::Cut | CommandId::CopyMerged | CommandId::CopyPixels | CommandId::DocumentProperties | CommandId::ImportReport
        | CommandId::NewDocument | CommandId::OpenDocument | CommandId::ExportDocument | CommandId::ExportAgain | CommandId::UseReferenceBelow
        | CommandId::SelectAll | CommandId::Deselect | CommandId::InvertSelection | CommandId::ClearLayer | CommandId::FillSelection | CommandId::FlatAllAreas
        | CommandId::ClearSelected | CommandId::ClearOutside | CommandId::CopySelectionToLayer | CommandId::CutSelectionToLayer
        | CommandId::DiscardPaintEdits | CommandId::LiquifyAdjust | CommandId::LiquifyReset | CommandId::MergeDown | CommandId::MergeGroup
        | CommandId::MergeVisible | CommandId::FlattenImage | CommandId::StampVisible | CommandId::NewDodgeBurnLayer
        | CommandId::FrequencySeparation | CommandId::BlendPerceptual | CommandId::BlendLinear | CommandId::LoadSelectionLayer
        | CommandId::InvertSelectionLayer | CommandId::InvertLayerMask | CommandId::LayerMaskEnabled | CommandId::ApplyLayerMask
        | CommandId::CanvasSize | CommandId::CropCanvasToSelection | CommandId::GrowSelection | CommandId::ShrinkSelection
        | CommandId::FeatherSelection | CommandId::BorderSelection | CommandId::SmoothSelection | CommandId::TransformSelectionOutline
        | CommandId::RefineEdge | CommandId::ImageSize | CommandId::RotateImageLeft | CommandId::RotateImageRight | CommandId::RotateImage180
        | CommandId::FlipImageHorizontal | CommandId::FlipImageVertical | CommandId::Trim | CommandId::RevealAll)
}

use serde::{Deserialize, Serialize};
use std::sync::Arc;



/// Shared placement for native search surfaces; toolkit themes supply colors,
/// typography, motion and the row grid.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct CommandSearchStyle {
    pub width: i32,
    pub inset: i32,
    pub gap: i32,
    pub top_min: i32,
    pub top_max: i32,
}
pub const COMMAND_SEARCH_STYLE: CommandSearchStyle = CommandSearchStyle {
    width: 560,
    inset: 12,
    gap: 8,
    top_min: 48,
    top_max: 192,
};

pub const COMMAND_SEARCH_RESULT_LIMIT: usize = 8;

impl CommandSearchStyle {
    pub fn placement(&self, viewport: [f32; 2], work_area: crate::Bounds, phone: bool) -> crate::Bounds {
        let top = if viewport[0] < 600. { 16. } else { self.top(viewport[1]) };
        let area = if phone { work_area } else { crate::Bounds { x: 0., y: 0., width: viewport[0], height: viewport[1] } };
        let width = (area.width - self.inset as f32 * 4.).max(0.).min(self.width as f32);
        crate::Bounds { x: area.x + (area.width - width) * 0.5, y: area.y + top.min(area.height), width, height: (area.height - top).max(0.) }
    }
    pub fn top(&self, height: f32) -> f32 {
        (height / 5.).clamp(self.top_min as f32, self.top_max as f32)
    }
}

/// Behavior scopes, independent of brush media, cycling families and edit target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    Drawing,
    Erasing,
    Blending,
    Warping,
    Selection,
    FillGradient,
    ShapesRulers,
    MoveTransform,
    ColorSampling,
    Navigation,
    Retouching,
}
impl ToolCategory {
    pub fn label(self) -> std::sync::Arc<str> { self.localized_label(&Localizer::shared(UiLanguage::English)) }
    pub fn localized_label(self, l: &Localizer) -> std::sync::Arc<str> {
        l.text(match self {
            Self::Drawing => MessageId::COMMANDS_DRAWING,
            Self::Erasing => MessageId::COMMANDS_ERASING,
            Self::Blending => MessageId::COMMANDS_BLENDING,
            Self::Warping => MessageId::COMMANDS_WARPING,
            Self::Selection => MessageId::COMMANDS_SELECTION,
            Self::FillGradient => MessageId::COMMANDS_FILL_AND_GRADIENT,
            Self::ShapesRulers => MessageId::COMMANDS_SHAPE_AND_RULER,
            Self::MoveTransform => MessageId::COMMANDS_MOVE_AND_TRANSFORM,
            Self::ColorSampling => MessageId::COMMANDS_COLOR_SAMPLING,
            Self::Navigation => MessageId::COMMANDS_NAVIGATION,
            Self::Retouching => MessageId::COMMANDS_RETOUCHING,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandFocus {
    #[default]
    Canvas,
    Palette,
    Text,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandParameter {
    pub numeric: NumericControl,
    pub value: f32,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandDescriptor {
    /// Stable wire identity, independent of labels and Rust Debug formatting.
    pub id: String,
    pub label: String,
    pub location: String,
    /// Concise behavior/scope help, or the menu location when available.
    /// Empty when there is nothing useful beyond the label; never filler.
    pub description: String,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub selected: bool,
    /// Only the first effective binding is shown in the compact command bar.
    pub shortcut: String,
    pub parameter: Option<CommandParameter>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CommandSearchView {
    pub dialog: crate::DialogIntent,
    pub query: String,
    pub results: Vec<CommandDescriptor>,
    pub selected: Option<usize>,
    pub parameter: Option<CommandDescriptor>,
    pub error: Option<String>,
    pub detail: String,
}

impl Default for CommandSearchView {
    fn default() -> Self { Self { dialog: Self::DIALOG,
        query:String::new(),results:Vec::new(),selected:None,parameter:None,error:None,detail:String::new() } }
}
impl CommandSearchView {
    pub const DIALOG: crate::DialogIntent=crate::DialogIntent {primary:Some(crate::DialogPrimary::Close),..crate::DialogIntent::canvas_panel(true)};
    pub fn target(&self) -> Option<&CommandDescriptor> {
        self.selected.and_then(|index| self.results.get(index))
    }
    fn refresh_detail(&mut self) {
        self.detail = self
            .error
            .clone()
            .or_else(|| self.parameter.as_ref().map(|d| d.description.clone()))
            .or_else(|| self.target().and_then(|d| d.disabled_reason.clone()))
            .unwrap_or_default();
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CommandSearchAction {
    /// Hosts report the meaningful editor surface before opening a popup.
    Focus {
        focus: CommandFocus,
    },
    /// Submit current native text, including when query publication is pending.
    Commit {
        text: String,
    },
    Search {
        text: String,
    },
    Query {
        text: String,
    },
    Move {
        delta: i32,
    },
    Select {
        id: String,
    },
    Execute {
        id: String,
        value: Option<String>,
    },
    Back,
    Dismiss { search_focused: bool, text: String },
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryCategory { Other, Brushes }

struct Entry {
    descriptor: CommandDescriptor,
    action: Option<UiAction>,
    search: String,
    label_search: String,
    canonical_search: String,
    alias_search: String,
    category: EntryCategory,
}

enum CommandSearchError {
    Numeric(NumericError),
    Message(MessageId),
    Disabled(String),
}

#[derive(Default)]
pub(super) struct CommandSearch {
    pub(super) revision: u64,
    entries: Vec<Entry>,
    recent: Vec<String>,
    epoch: u64,
    focus: CommandFocus,
    error_copy: Option<CommandSearchError>,
}

/// Existing snake_case action tags and parameter names are the public wire
/// contract. Active-layer commands omit the ephemeral layer ID; toggles omit
/// their next boolean value. Saved-selection and resource IDs remain explicit.
pub(super) fn identity(action: &UiAction) -> String {
    let action = action.unscoped();
    let mut value = serde_json::to_value(action).expect("serializable action");
    if let UiAction::Customize {
        action: CustomizationAction::SetPanelVisible { panel, .. },
    } = action
    {
        return format!("panel.visibility:{}", serde_json::to_string(panel).unwrap());
    }
    if let UiAction::Invoke { command } = action {
        return format!(
            "command.{}",
            serde_json::to_value(command).unwrap().as_str().unwrap()
        );
    }
    if let UiAction::Effect { .. } = action
        && let Some(fields) = value["action"].as_object_mut()
    {
        fields.remove("layer");
    }
    if let UiAction::Selection {
        action: SelectionAction::LoadCoverage { .. } | SelectionAction::NewLayer { .. },
    } = action
        && let Some(fields) = value["action"].as_object_mut()
    {
        fields.remove("id");
        fields.remove("parent");
    }
    if let UiAction::Layer { .. } = action
        && let Some(fields) = value["action"].as_object_mut() {
        fields.remove("id");
        if fields.get("value").is_some_and(serde_json::Value::is_boolean) {
            fields.remove("value");
        }
    }
    format!("action:{}", value)
}

fn entry(
    label: impl AsRef<str>,
    category: impl AsRef<str>,
    action: UiAction,
    enabled: bool,
    selected: Option<bool>,
    context: (&Settings, Platform, &Localizer),
) -> Entry {
    let (settings, platform, l) = context;
    let label = label.as_ref();
    let category = category.as_ref();
    let action = crate::shortcuts::action_command(&action)
        .map(|command| UiAction::Invoke { command })
        .unwrap_or(action);
    let presentation_label = match &action {
        UiAction::Invoke { .. } => label.to_owned(),
        _ => label.to_owned(),
    };
    let label = presentation_label.as_str();
    let shortcut = settings
        .action_keys(&action, platform)
        .into_iter()
        .find(|k| k.available(platform))
        .map(|k| k.localized_label(platform, l))
        .unwrap_or_default();
    let aliases = match &action {
        UiAction::Invoke {
            command: CommandId::Settings,
        } => Some(MessageId::COMMANDS_ALIAS_SETTINGS),
        UiAction::Invoke {
            command: CommandId::Eyedropper,
        } => Some(MessageId::COMMANDS_ALIAS_EYEDROPPER),
        UiAction::Invoke {
            command: CommandId::Move,
        } => Some(MessageId::COMMANDS_ALIAS_MOVE),
        UiAction::Invoke {
            command: CommandId::ScaleRotate,
        } => Some(MessageId::COMMANDS_ALIAS_SCALE_ROTATE),
        UiAction::Invoke {
            command: CommandId::FitCanvas,
        } => Some(MessageId::COMMANDS_ALIAS_FIT_CANVAS),
        UiAction::Invoke {
            command: CommandId::KeepCanvasUpright,
        } => Some(MessageId::COMMANDS_ALIAS_KEEP_CANVAS_UPRIGHT),
        UiAction::Invoke {
            command: CommandId::Deselect,
        } => Some(MessageId::COMMANDS_ALIAS_DESELECT),
        UiAction::Invoke {
            command: CommandId::ToggleTheme,
        } => Some(MessageId::COMMANDS_ALIAS_TOGGLE_THEME),
        UiAction::Invoke {
            command: CommandId::GrowSelection,
        } => Some(MessageId::COMMANDS_ALIAS_GROW_SELECTION),
        UiAction::Invoke {
            command: CommandId::RefineEdge,
        } => Some(MessageId::COMMANDS_ALIAS_REFINE_EDGE),
        UiAction::Invoke {
            command: CommandId::ShrinkSelection,
        } => Some(MessageId::COMMANDS_ALIAS_SHRINK_SELECTION),
        UiAction::Invoke {
            command: CommandId::FeatherSelection,
        } => Some(MessageId::COMMANDS_ALIAS_FEATHER_SELECTION),
        UiAction::Invoke {
            command: CommandId::BorderSelection,
        } => Some(MessageId::COMMANDS_ALIAS_BORDER_SELECTION),
        UiAction::Invoke {
            command: CommandId::SmoothSelection,
        } => Some(MessageId::COMMANDS_ALIAS_SMOOTH_SELECTION),
        UiAction::Invoke {
            command: CommandId::TransformSelectionOutline,
        } => Some(MessageId::COMMANDS_ALIAS_TRANSFORM_SELECTION_OUTLINE),
        UiAction::Invoke {
            command: CommandId::MoveLeaveCopy,
        } => Some(MessageId::COMMANDS_ALIAS_MOVE_LEAVE_COPY),
        UiAction::Invoke {
            command: CommandId::CopyMerged,
        } => Some(MessageId::COMMANDS_ALIAS_COPY_MERGED),
        UiAction::Invoke {
            command: CommandId::PasteImage,
        } => Some(MessageId::COMMANDS_ALIAS_PASTE_IMAGE),
        UiAction::Invoke {
            command: CommandId::NewDodgeBurnLayer,
        } => Some(MessageId::COMMANDS_ALIAS_NEW_DODGE_BURN_LAYER),
        UiAction::Invoke {
            command: CommandId::NewVectorLayer,
        } => Some(MessageId::COMMANDS_ALIAS_NEW_VECTOR_LAYER),
        UiAction::Invoke {
            command: CommandId::EditPoints,
        } => Some(MessageId::COMMANDS_ALIAS_EDIT_POINTS),
        UiAction::Invoke {
            command: CommandId::CorrectLine,
        } => Some(MessageId::COMMANDS_ALIAS_CORRECT_LINE),
        UiAction::Invoke {
            command: CommandId::Text | CommandId::NewText,
        } => Some(MessageId::COMMANDS_ALIAS_TEXT),
        UiAction::Invoke {
            command: CommandId::Balloon,
        } => Some(MessageId::COMMANDS_ALIAS_BALLOON),
        UiAction::Invoke {
            command: CommandId::BendText | CommandId::DistortText,
        } => Some(MessageId::COMMANDS_ALIAS_SHAPE_TEXT),
        UiAction::Invoke {
            command: CommandId::TextOnPath | CommandId::FlipTextSide,
        } => Some(MessageId::COMMANDS_ALIAS_TEXT_ON_PATH),
        UiAction::Invoke {
            command: CommandId::ConvertToPaths,
        } => Some(MessageId::COMMANDS_ALIAS_CONVERT_TO_PATHS),
        UiAction::Invoke {
            command: CommandId::AdjustLetters,
        } => Some(MessageId::COMMANDS_ALIAS_ADJUST_LETTERS),
        UiAction::Invoke {
            command: CommandId::Eraser | CommandId::EraseToIntersection,
        } => Some(MessageId::COMMANDS_ALIAS_ERASER),
        UiAction::Layer {
            action: LayerAction::Tool {
                tool: LayerCanvasTool::Figure {
                    shape: FigureShape::Path,
                    ..
                },
            },
        } => Some(MessageId::COMMANDS_ALIAS_PATH),
        UiAction::Invoke {
            command: CommandId::FrequencySeparation,
        } => Some(MessageId::COMMANDS_ALIAS_FREQUENCY_SEPARATION),
        UiAction::Invoke {
            command: CommandId::EditLastStroke,
        } => Some(MessageId::COMMANDS_ALIAS_EDIT_LAST_STROKE),
        UiAction::Invoke {
            command: CommandId::PauseRuler,
        } => Some(MessageId::COMMANDS_ALIAS_PAUSE_RULER),
        UiAction::Layer {
            action: LayerAction::Tool {
                tool: LayerCanvasTool::Ruler { kind: RulerKind::Straight },
            },
        } => Some(MessageId::TOOL_RULERS_PARALLEL),
        UiAction::Layer {
            action: LayerAction::Tool {
                tool: LayerCanvasTool::Ruler { kind: RulerKind::Symmetry },
            },
        } => Some(MessageId::COMMANDS_ALIAS_SYMMETRY),
        UiAction::Layer {
            action: LayerAction::Tool {
                tool: LayerCanvasTool::Ruler { kind: RulerKind::Perspective },
            },
        } => Some(MessageId::COMMANDS_ALIAS_PERSPECTIVE),
        UiAction::Selection {
            action: SelectionAction::QuickSelection,
        } => Some(MessageId::COMMANDS_ALIAS_QUICK_SELECTION),
        UiAction::Selection {
            action: SelectionAction::MagneticLasso,
        } => Some(MessageId::COMMANDS_ALIAS_MAGNETIC_LASSO),
        _ => None,
    };
    let english = Localizer::shared(UiLanguage::English);
    let aliases = aliases.map_or_else(String::new, |id| format!("{} {}", l.text(id), english.text(id)));
    let canonical = match &action {
        UiAction::Invoke { command } => command.localized_label(&english).to_string(),
        UiAction::CycleTool { family } => family.localized_label(&english).to_string(),
        UiAction::SelectBrush { id } => tools::brush_label_localized(*id, &english).map_or_else(String::new, |label| label.to_string()),
        UiAction::SelectBrushSet { group } => group.localized_label(&english).to_string(),
        UiAction::SelectLibrarySet { set: crate::brush_library::SetKey::Builtin(group) } => group.localized_label(&english).to_string(),
        _ => String::new(),
    };
    Entry {
        descriptor: CommandDescriptor {
            id: identity(&action),
            label: label.into(),
            location: String::new(),
            description: action_description(&action, l),
            enabled,
            disabled_reason: None,
            selected: selected.unwrap_or(false),
            shortcut,
            parameter: None,
        },
        action: Some(action.clone()),
        search: crate::search::normalize(&format!("{label} {category} {aliases} {canonical}")),
        label_search: crate::search::normalize(label),
        canonical_search: crate::search::normalize(&canonical),
        alias_search: crate::search::normalize(&aliases),
        category: EntryCategory::Other,
    }
}

fn action_description(action: &UiAction, l: &Localizer) -> String {
    use CommandId::*;
    match action.unscoped() {
        UiAction::Invoke { command } => match command {
            DrawingBrush => l.text(MessageId::COMMANDS_HELP_DRAWING_BRUSH).to_string(),
            Sculpt => l.text(MessageId::COMMANDS_HELP_SCULPT).to_string(),
            Pen | Pencil | Brush | Eraser | Airbrush | Blend | Liquify => {
                l.text(MessageId::COMMANDS_HELP_PEN).to_string()
            }
            Clone => l.text(MessageId::COMMANDS_HELP_CLONE).to_string(),
            Heal => l.text(MessageId::COMMANDS_HELP_HEAL).to_string(),
            SpotHeal => l.text(MessageId::COMMANDS_HELP_SPOT_HEAL).to_string(),
            Select => l.text(MessageId::COMMANDS_HELP_SELECT).to_string(),
            SelectionBrush => l.text(MessageId::COMMANDS_HELP_SELECTION_BRUSH).to_string(),
            SelectionSnap => l.text(MessageId::COMMANDS_HELP_SELECTION_SNAP).to_string(),
            SelectionIntersect => l.text(MessageId::COMMANDS_HELP_SELECTION_INTERSECT).to_string(),
            SelectionVisible => l.text(MessageId::COMMANDS_HELP_SELECTION_VISIBLE).to_string(),
            SelectionEditing => l.text(MessageId::COMMANDS_HELP_SELECTION_EDITING).to_string(),
            SelectionReference => l.text(MessageId::COMMANDS_HELP_SELECTION_REFERENCE).to_string(),
            SelectionFixedRatio => l.text(MessageId::COMMANDS_HELP_SELECTION_FIXED_RATIO).to_string(),
            SelectionFixedSize => l.text(MessageId::COMMANDS_HELP_SELECTION_FIXED_SIZE).to_string(),
            FigureSquare => l.text(MessageId::COMMANDS_HELP_FIGURE_SQUARE).to_string(),
            QuickMask => l.text(MessageId::COMMANDS_HELP_QUICK_MASK).to_string(),
            Reselect => l.text(MessageId::COMMANDS_HELP_RESELECT).to_string(),
            SaveSelectionLayer => l.text(MessageId::COMMANDS_HELP_SAVE_SELECTION_LAYER).to_string(),
            Move => l.text(MessageId::COMMANDS_HELP_MOVE).to_string(),
            TransformAgain => l.text(MessageId::COMMANDS_TRANSFORM_AGAIN_HELP).to_string(),
            TransformSnapping => l.text(MessageId::COMMANDS_TRANSFORM_SNAPPING_HELP).to_string(),
            ScaleRotate => l.text(MessageId::COMMANDS_HELP_SCALE_ROTATE).to_string(),
            FitCanvas => l.text(MessageId::COMMANDS_HELP_FIT_CANVAS).to_string(),
            ActualPixels => l.text(MessageId::COMMANDS_HELP_ACTUAL_PIXELS).to_string(),
            FlipHorizontal | FlipVertical => l.text(MessageId::COMMANDS_HELP_FLIP_HORIZONTAL).to_string(),
            RotateLeft | RotateRight => String::new(),
            UndoWorkspace => l.text(MessageId::COMMANDS_HELP_UNDO_WORKSPACE).to_string(),
            RedoWorkspace => l.text(MessageId::COMMANDS_HELP_REDO_WORKSPACE).to_string(),
            ZenMode => l.text(MessageId::COMMANDS_HELP_ZEN_MODE).to_string(),
            ShowCanvasActionBar => l.text(MessageId::COMMANDS_HELP_SHOW_CANVAS_ACTION_BAR).to_string(),
            ShowToolSettingsBar => l.text(MessageId::COMMANDS_HELP_SHOW_TOOL_SETTINGS_BAR).to_string(),
            KeepCanvasUpright => l.text(MessageId::COMMANDS_HELP_KEEP_CANVAS_UPRIGHT).to_string(),
            TransformFlipHorizontal | TransformFlipVertical => l.text(MessageId::COMMANDS_HELP_TRANSFORM_FLIP_HORIZONTAL).to_string(),
            TransformRotateLeft | TransformRotateRight => l.text(MessageId::COMMANDS_HELP_TRANSFORM_ROTATE_LEFT).to_string(),
            ResetTransform => l.text(MessageId::COMMANDS_HELP_RESET_TRANSFORM).to_string(),
            RemoveSelectionPoint => l.text(MessageId::COMMANDS_HELP_REMOVE_SELECTION_POINT).to_string(),
            MaskSelection => l.text(MessageId::COMMANDS_HELP_MASK_SELECTION).to_string(),
            TransformFree | TransformUniform => l.text(MessageId::COMMANDS_HELP_TRANSFORM_FREE).to_string(),
            TransformDistort => l.text(MessageId::COMMANDS_HELP_TRANSFORM_DISTORT).to_string(),
            TransformPerspective => l.text(MessageId::COMMANDS_HELP_TRANSFORM_PERSPECTIVE).to_string(),
            TransformNearest | TransformBilinear | TransformBicubic | TransformLanczos => l.text(MessageId::COMMANDS_HELP_TRANSFORM_NEAREST).to_string(),
            TransformWarp => l.text(MessageId::COMMANDS_HELP_TRANSFORM_WARP).to_string(),
            WarpGridThree | WarpGridFour | WarpGridFive => l.text(MessageId::COMMANDS_HELP_WARP_GRID_THREE).to_string(),
            UseReferenceBelow => l.text(MessageId::COMMANDS_HELP_USE_REFERENCE_BELOW).to_string(),
            CloneSourceArm => l.text(MessageId::COMMANDS_HELP_CLONE_SOURCE_ARM).to_string(),
            CloneAligned => l.text(MessageId::COMMANDS_HELP_CLONE_ALIGNED).to_string(),
            CloneFlipHorizontal | CloneFlipVertical => l.text(MessageId::COMMANDS_HELP_CLONE_FLIP_HORIZONTAL).to_string(),
            CloneResetOffset => l.text(MessageId::COMMANDS_HELP_CLONE_RESET_OFFSET).to_string(),
            ClearLayer => l.text(MessageId::COMMANDS_HELP_CLEAR_LAYER).to_string(),
            ClearSelected => l.text(MessageId::COMMANDS_HELP_CLEAR_SELECTED).to_string(),
            ClearOutside => l.text(MessageId::COMMANDS_HELP_CLEAR_OUTSIDE).to_string(),
            CopySelectionToLayer => l.text(MessageId::COMMANDS_HELP_COPY_SELECTION_TO_LAYER).to_string(),
            CutSelectionToLayer => l.text(MessageId::COMMANDS_HELP_CUT_SELECTION_TO_LAYER).to_string(),
            DiscardPaintEdits => l.text(MessageId::COMMANDS_HELP_DISCARD_PAINT_EDITS).to_string(),
            MergeDown => l.text(MessageId::COMMANDS_HELP_MERGE_DOWN).to_string(),
            MergeGroup => l.text(MessageId::COMMANDS_HELP_MERGE_GROUP).to_string(),
            MergeVisible => l.text(MessageId::COMMANDS_HELP_MERGE_VISIBLE).to_string(),
            FlattenImage => l.text(MessageId::COMMANDS_HELP_FLATTEN_IMAGE).to_string(),
            StampVisible => l.text(MessageId::COMMANDS_HELP_STAMP_VISIBLE).to_string(),
            BlendPerceptual => l.text(MessageId::COMMANDS_HELP_BLEND_PERCEPTUAL).to_string(),
            BlendLinear => l.text(MessageId::COMMANDS_HELP_BLEND_LINEAR).to_string(),
            LoadSelectionLayer => l.text(MessageId::COMMANDS_HELP_LOAD_SELECTION_LAYER).to_string(),
            InvertSelectionLayer => l.text(MessageId::COMMANDS_HELP_INVERT_SELECTION_LAYER).to_string(),
            InvertLayerMask => l.text(MessageId::COMMANDS_HELP_INVERT_LAYER_MASK).to_string(),
            LayerMaskEnabled => l.text(MessageId::COMMANDS_HELP_LAYER_MASK_ENABLED).to_string(),
            ApplyLayerMask => l.text(MessageId::COMMANDS_HELP_APPLY_LAYER_MASK).to_string(),
            EditLayerMask => l.text(MessageId::COMMANDS_HELP_EDIT_LAYER_MASK).to_string(),
            EditLayerContent => l.text(MessageId::COMMANDS_HELP_EDIT_LAYER_CONTENT).to_string(),
            LassoFill => l.text(MessageId::COMMANDS_HELP_LASSO_FILL).to_string(),
            EncloseFill => l.text(MessageId::COMMANDS_HELP_ENCLOSE_FILL).to_string(),
            PaintUnfilled => l.text(MessageId::COMMANDS_HELP_PAINT_UNFILLED).to_string(),
            CanvasSize => l.text(MessageId::COMMANDS_HELP_CANVAS_SIZE).to_string(),
            CropCanvasToSelection => l.text(MessageId::COMMANDS_HELP_CROP_CANVAS_TO_SELECTION).to_string(),
            RefineEdge => l.text(MessageId::COMMANDS_HELP_REFINE_EDGE).to_string(),
            EdgeRefine => l.text(MessageId::COMMANDS_HELP_EDGE_REFINE).to_string(),
            EdgeKeep => l.text(MessageId::COMMANDS_HELP_EDGE_KEEP).to_string(),
            EdgeRemove => l.text(MessageId::COMMANDS_HELP_EDGE_REMOVE).to_string(),
            EdgeRemoveFringe => l.text(MessageId::COMMANDS_HELP_EDGE_REMOVE_FRINGE).to_string(),
            GrowSelection => l.text(MessageId::COMMANDS_HELP_GROW_SELECTION).to_string(),
            ShrinkSelection => l.text(MessageId::COMMANDS_HELP_SHRINK_SELECTION).to_string(),
            FeatherSelection => l.text(MessageId::COMMANDS_HELP_FEATHER_SELECTION).to_string(),
            BorderSelection => l.text(MessageId::COMMANDS_HELP_BORDER_SELECTION).to_string(),
            SmoothSelection => l.text(MessageId::COMMANDS_HELP_SMOOTH_SELECTION).to_string(),
            TransformSelectionOutline => l.text(MessageId::COMMANDS_HELP_TRANSFORM_SELECTION_OUTLINE).to_string(),
            Crop => l.text(MessageId::COMMANDS_HELP_CROP).to_string(),
            CropSwapOrientation => l.text(MessageId::COMMANDS_HELP_CROP_SWAP_ORIENTATION).to_string(),
            CropCycleOverlay => l.text(MessageId::COMMANDS_HELP_CROP_CYCLE_OVERLAY).to_string(),
            CropStraighten => l.text(MessageId::COMMANDS_HELP_CROP_STRAIGHTEN).to_string(),
            CropDeleteCroppedPixels => l.text(MessageId::COMMANDS_HELP_CROP_DELETE_CROPPED_PIXELS).to_string(),
            StraightenToGuide => l.text(MessageId::COMMANDS_HELP_STRAIGHTEN_TO_GUIDE).to_string(),
            CropFitContent => l.text(MessageId::COMMANDS_HELP_CROP_FIT_CONTENT).to_string(),
            ImageSize => l.text(MessageId::COMMANDS_HELP_IMAGE_SIZE).to_string(),
            RotateImageLeft | RotateImageRight | RotateImage180 => l.text(MessageId::COMMANDS_HELP_ROTATE_IMAGE_LEFT).to_string(),
            FlipImageHorizontal | FlipImageVertical => l.text(MessageId::COMMANDS_HELP_FLIP_IMAGE_HORIZONTAL).to_string(),
            Trim => l.text(MessageId::COMMANDS_HELP_TRIM).to_string(),
            RevealAll => l.text(MessageId::COMMANDS_HELP_REVEAL_ALL).to_string(),
            MoveLeaveCopy => l.text(MessageId::COMMANDS_HELP_MOVE_LEAVE_COPY).to_string(),
            ObjectAllLayers => l.text(MessageId::COMMANDS_HELP_OBJECT_ALL_LAYERS).to_string(),
            Copy => l.text(MessageId::COMMANDS_HELP_COPY).to_string(),
            Cut => l.text(MessageId::COMMANDS_HELP_CUT).to_string(),
            CopyMerged => l.text(MessageId::COMMANDS_HELP_COPY_MERGED).to_string(),
            CopyPixels => l.text(MessageId::COMMANDS_HELP_COPY_PIXELS).to_string(),
            PasteImage => l.text(MessageId::COMMANDS_HELP_PASTE_IMAGE).to_string(),
            PasteAsNewImage => l.text(MessageId::COMMANDS_HELP_PASTE_AS_NEW_IMAGE).to_string(),
            PasteAtView => l.text(MessageId::COMMANDS_HELP_PASTE_AT_VIEW).to_string(),
            PasteAtCursor => l.text(MessageId::COMMANDS_HELP_PASTE_AT_CURSOR).to_string(),
            PasteInPlace => l.text(MessageId::COMMANDS_HELP_PASTE_IN_PLACE).to_string(),
            PasteInto => l.text(MessageId::COMMANDS_HELP_PASTE_INTO).to_string(),
            NewDodgeBurnLayer => l.text(MessageId::COMMANDS_HELP_NEW_DODGE_BURN_LAYER).to_string(),
            FrequencySeparation => l.text(MessageId::COMMANDS_HELP_FREQUENCY_SEPARATION).to_string(),
            ColorMixOklab | ColorMixLinear | ColorMixClassic | ColorMixPaint => l.text(MessageId::COMMANDS_HELP_COLOR_MIX_OKLAB).to_string(),
            TaperAuto | TaperOff | TaperFixed | TaperProportional => l.text(MessageId::COMMANDS_HELP_TAPER).to_string(),
            EditLastStroke => l.text(MessageId::COMMANDS_HELP_EDIT_LAST_STROKE).to_string(),
            _ => String::new(),
        },
        UiAction::CycleTool { .. } => l.text(MessageId::COMMANDS_CYCLE_THROUGH_TOOLS_IN_THIS_FAMILY).to_string(),
        UiAction::Selection { action: SelectionAction::QuickSelection } => {
            l.text(MessageId::COMMANDS_HELP_SELECTION_SNAP).to_string()
        }
        UiAction::Selection { action: SelectionAction::MagneticLasso } => l.text(MessageId::COMMANDS_HELP_LASSO_SNAP).to_string(),
        _ => String::new(),
    }
}

fn menu_entries(
    items: Vec<Vec<ContextMenuItem>>,
    path: &str,
    entries: &mut Vec<Entry>,
    alias: &dyn Fn(UiAction) -> UiAction,
    settings: &Settings,
    platform: Platform,
    l: &Localizer,
) {
    for item in items.into_iter().flatten() {
        if let Some(action) = item.action {
            let mut item_entry = entry(
                &item.label,
                path,
                alias(action),
                item.enabled,
                item.selected,
                (settings, platform, l),
            );
            item_entry.descriptor.location = path.to_owned();
            if item_entry.descriptor.description.is_empty() {
                item_entry.descriptor.description = command_text(l, MessageId::COMMANDS_MENU_LOCATION, &[("path", path.to_owned()), ("label", item.label.to_string())]);
            }
            entries.push(item_entry);
        }
        if !item.sections.is_empty() {
            menu_entries(
                item.sections,
                &command_text(l, MessageId::COMMANDS_PATH, &[("path", path.to_owned()), ("label", item.label.to_string())]),
                entries,
                alias,
                settings, platform, l,
            );
        }
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn command_search_revision(&self) -> u64 {
        self.command_search.revision
    }
    pub fn set_command_focus(&mut self, focus: CommandFocus) {
        if self.state.command_search.is_none() {
            self.command_search.focus = focus;
        }
    }
    pub(crate) fn tool_category(tool: LayerCanvasTool, brush: Tool) -> ToolCategory {
        use LayerCanvasTool as T;
        match tool {
            T::Paint => match brush {
                Tool::Eraser => ToolCategory::Erasing,
                Tool::Blend => ToolCategory::Blending,
                Tool::Liquify => ToolCategory::Warping,
                Tool::Clone | Tool::Heal | Tool::SpotHeal => ToolCategory::Retouching,
                _ => ToolCategory::Drawing,
            },
            T::Hand | T::Zoom | T::RotateView => ToolCategory::Navigation,
            T::PickVisible | T::PickLayer => ToolCategory::ColorSampling,
            T::Move | T::EditPoints | T::CorrectLine | T::Transform | T::Crop => ToolCategory::MoveTransform,
            T::Figure { .. } | T::Ruler { .. } | T::Text => ToolCategory::ShapesRulers,
            T::Gradient { .. } | T::LassoFill | T::EncloseFill { .. } | T::PaintUnfilled {..} | T::Region { fill: true, .. } => {
                ToolCategory::FillGradient
            }
            _ => ToolCategory::Selection,
        }
    }
    #[cfg(test)]
    pub fn command_catalog(&self) -> Vec<CommandDescriptor> {
        self.catalog_entries()
            .into_iter()
            .map(|e| e.descriptor)
            .collect()
    }

    fn catalog_entries(&self) -> Vec<Entry> {
        let l = self.localization();
        let english = Localizer::shared(UiLanguage::English);
        let settings = &self.state.settings;
        let platform = self.state.platform;
        let document = self.engine.document();
        let active = document.working.occurrence.map(super::occurrence_token).unwrap_or(0);
        let idle = self.require_idle().is_ok();
        let managed = self.managed_workspace.is_some();
        let artwork = !document.working.target.is_some_and(layer_core::SourceTarget::is_coverage);
        let alias = |action: UiAction| {
            let action = action.unscoped().clone();
            let command = match &action {
                UiAction::Layer { action: LayerAction::DeleteSelected } => CommandId::DeleteLayer,
                UiAction::Layer { action: LayerAction::Delete { id } }
                    if *id == active && self.selected_layers().len() == 1 && document.working.occurrence.is_some_and(|h| self.selected_layers().contains(&h)) => CommandId::DeleteLayer,
                UiAction::Layer { action: LayerAction::RasterizeSource { id } } if *id == active && artwork => {
                    CommandId::RasterizeSource
                }
                UiAction::Layer { action: LayerAction::RepairSourceProfile { id } } if *id == active && artwork => {
                    CommandId::RepairSourceProfile
                }
                UiAction::WorkspaceManager { command: WorkspaceCommand::ResetLayout { .. } } if managed => CommandId::ResetLayout,
                _ => return action,
            };
            UiAction::Invoke { command }
        };
        let mut entries = Vec::new();
        for menu in ApplicationMenu::ALL {
            menu_entries(
                self.application_menu(menu).sections,
                &menu.localized_label(l),
                &mut entries,
                &alias,
                settings, platform, l,
            );
        }
        // Menus own their ordering and validation. Commands outside menus still
        // share CommandState, including selection submodes and temporary locks.
        for command in CommandId::ALL
            .into_iter()
            .filter(|c| self.state.command_available(*c) && !self.proof_panel_command(*c))
        {
            let state = self.command(command);
            let label = if tool_settings::color_mixing(command).is_some() {
                command_text(
                    l,
                    MessageId::COMMANDS_PATH,
                    &[
                        ("path", l.text(MessageId::TOOL_ACTION_GROUP_COLOR_MIXING).to_string()),
                        ("label", state.label.to_string()),
                    ],
                )
            } else {
                state.label.to_string()
            };
            entries.push(entry(
                &label,
                l.text(MessageId::COMMANDS_COMMANDS),
                UiAction::Invoke { command },
                state.enabled,
                state.checkable.then_some(state.selected),
                (settings, platform, l),
            ));
            if command == CommandId::SelectionSnap && self.layer_interaction.tool.selection_tool().is_some_and(|tool| self.selection_tools.options.edge_snap(tool).is_some()) {
                entries.last_mut().unwrap().descriptor.description = l.text(MessageId::COMMANDS_HELP_LASSO_SNAP).to_string();
            }
        }
        for (tool, action) in [(SelectionTool::Brush, SelectionAction::QuickSelection), (SelectionTool::Polygon, SelectionAction::MagneticLasso)] {
            let label = command_text(l, MessageId::COMMANDS_PATH, &[
                ("path", tool.command().localized_label(l).to_string()),
                ("label", l.text(MessageId::COMMAND_SELECTION_SNAP).to_string()),
            ]);
            entries.push(entry(
                &label,
                l.text(MessageId::COMMANDS_TOOLS),
                UiAction::Selection { action },
                idle && self.snap_refusal_with(Some(tool)).is_none(),
                Some(self.layer_interaction.tool.selection_tool() == Some(tool) && self.snap_selected()),
                (settings, platform, l),
            ));
        }
        for family in ToolFamily::ALL {
            entries.push(entry(
                family.localized_label(l),
                l.text(MessageId::COMMANDS_TOOLS),
                UiAction::CycleTool { family },
                idle,
                None,
                (settings, platform, l),
            ));
        }
        let resolved = &self.state.library_faces.resolved;
        for &set in resolved.all_sets() {
            let category_label = resolved.set_label(&self.tools, set, l);
            for &id in resolved.brushes_of(set) {
                let Some(label) = self.tools.label(id, l) else {
                    continue;
                };
                let mut item = entry(
                    &label,
                    l.text(MessageId::COMMANDS_BRUSHES),
                    UiAction::SelectBrush { id },
                    idle,
                    None,
                    (settings, platform, l),
                );
                item.category = EntryCategory::Brushes;
                item.descriptor.location = category_label.to_string();
                item.descriptor.description = command_text(
                    l,
                    MessageId::COMMANDS_BRUSH_PRESET_HELP,
                    &[("category", category_label.to_string())],
                );
                entries.push(item);
            }
            let set_action = match set {
                crate::brush_library::SetKey::Builtin(group) => UiAction::SelectBrushSet { group },
                crate::brush_library::SetKey::Own(_) => UiAction::SelectLibrarySet { set },
            };
            let mut set_item = entry(
                command_text(l, MessageId::COMMANDS_BRUSH_SET_LABEL, &[("label", category_label.to_string())]),
                l.text(MessageId::COMMANDS_BRUSH_SETS),
                set_action,
                idle,
                None,
                (settings, platform, l),
            );
            set_item.descriptor.description = l.text(MessageId::COMMANDS_USE_THE_LAST_BRUSH_CHOSEN_IN_THIS_SET).to_string();
            entries.push(set_item);
        }
        let current = self.layer_interaction.tool;
        let (shape, paint) = self.layer_interaction.figure;
        let shape_gradient=self.layer_interaction.gradient.shape;
        for representative in [
            LayerCanvasTool::Ruler { kind: RulerKind::Straight },
            LayerCanvasTool::Figure { shape, paint },
            LayerCanvasTool::Region { fill: false, source: RegionSource::Visible },
            LayerCanvasTool::Region { fill: true, source: RegionSource::Visible },
            LayerCanvasTool::Gradient {shape:shape_gradient},
        ] {
            use LayerCanvasTool as T;
            let same = match (current, representative) {
                (T::Region { fill: a, .. }, T::Region { fill: b, .. }) => a == b,
                (a, b) => std::mem::discriminant(&a) == std::mem::discriminant(&b),
            };
            let tool = if same { current } else { representative };
            let command = crate::shortcuts::tool_command(&UiAction::Layer { action: LayerAction::Tool { tool } });
            let family = command.map_or_else(String::new, |command| self.command(command).label.to_string());
            let view = tools::view(&self.state.brush, self.state.shown_tool(), tool, &self.tools, &self.state.library_faces.resolved, false, l);
            let choices = command.and_then(|command| (ToolbarControl::Command { command }).tool_group())
                .into_iter().flat_map(|group| self.group_choices(group, None).into_iter().map(|(_, item)| item));
            for item in choices.chain(view.subtools) {
                if !matches!(item.action, UiAction::Invoke { .. }) {
                    entries.push(entry(
                        command_text(l, MessageId::COMMANDS_PATH, &[("path", family.to_string()), ("label", item.label.to_string())]),
                        l.text(MessageId::COMMANDS_TOOL_OPTIONS),
                        item.action,
                        idle,
                        Some(same && item.selected),
                        (settings, platform, l),
                    ));
                }
            }
        }
        for option in self.state.tool_options() {
            if let ToolOption::Choice { label, items, .. } = option {
                for item in items.into_iter().map(|mut item| {
                    if let UiAction::ChooseToolVariant { variant, .. } = item.action { item.action = self.variant_action(variant); }
                    item
                }).filter(|i| {
                    !matches!(
                        i.action,
                        UiAction::Invoke { .. }
                            | UiAction::SelectBrush { .. }
                            | UiAction::SelectToolGroup { .. }
                            | UiAction::SelectLibrarySet { .. }
                    )
                }) {
                    let family = crate::shortcuts::tool_command(&item.action)
                        .map_or_else(|| label.to_string(), |command| self.command(command).label.to_string());
                    entries.push(entry(
                        command_text(l, MessageId::COMMANDS_PATH, &[("path", family.to_string()), ("label", item.label.to_string())]),
                        l.text(MessageId::COMMANDS_TOOL_OPTIONS),
                        item.action,
                        idle,
                        Some(item.selected),
                        (settings, platform, l),
                    ));
                }
            }
        }
        for setting in &self.state.tool_settings {
            let named = |l: &Localizer, label: Arc<str>| if tool_settings::angle_follow_of(setting.id).is_some_and(|follow| follow.menu == tool_settings::ANGLE_FOLLOW) {
                command_text(l, MessageId::COMMANDS_PATH, &[("path", l.text(MessageId::BRUSH_SETTINGS_ANGLE_FOLLOW).to_string()), ("label", label.to_string())]).into()
            } else {
                label
            };
            let item = parameter_entry(
                format!("tool_setting.{}", setting.id),
                named(l, setting.label.clone()),
                &named(&english, tool_settings::named(setting.id, setting.label_id, &english)),
                l.text(MessageId::COMMANDS_TOOL_SETTINGS),
                &setting.label,
                &setting.numeric,
                setting.value,
                UiAction::SetToolSetting {
                    id: setting.id.into(),
                    value: setting.value,
                },
                idle,
                settings, platform, l,
            );
            entries.push(item);
        }
        let properties = &self.state.layer_properties;
        if properties.layer == Some(active)
            && !self.selection_masks.quick()
            && document.working.occurrence.and_then(|handle| document.scene().occurrence(handle)).is_some_and(|l| l.kind() != LayerKind::Selection)
        {
            let canonical_properties = effects::properties(
                document,
                self.state.settings.selection_painting,
                &self.papers,
                self.path_styles().as_ref(),
                self.text_properties().as_ref(),
                &english,
            );
            let set = |key: &str, value| UiAction::Effect {
                action: EffectAction::Set { layer: active, key: key.into(), value },
            };
            for control in properties.controls.iter().filter(|c| c.key != "blend") {
                let context = command_text(l, MessageId::COMMANDS_PROPERTY_CONTEXT, &[("context", properties.title.to_string()), ("label", control.label.to_string())]);
                let label = if control.key == "opacity" {
                    l.text(MessageId::COMMANDS_LAYER_OPACITY_LABEL).to_string()
                } else {
                    command_text(l, MessageId::COMMANDS_PROPERTY_LABEL, &[("context", properties.title.to_string()), ("label", control.label.to_string())])
                };
                match (&control.kind, &control.value) {
                    (PropertyKind::Number { numeric }, layer_core::EffectValue::Number(value)) => {
                        entries.push(parameter_entry(
                            format!("layer_property.{}", control.key),
                            &label,
                            &if control.key == "opacity" {
                                english.text(MessageId::COMMANDS_LAYER_OPACITY_LABEL).to_string()
                            } else {
                                let canonical = canonical_properties.controls.iter().find(|item| item.key == control.key).expect("same property schema");
                                command_text(&english, MessageId::COMMANDS_PROPERTY_LABEL, &[("context", canonical_properties.title.to_string()), ("label", canonical.label.to_string())])
                            },
                            l.text(MessageId::COMMANDS_LAYER_PROPERTIES),
                            &context,
                            numeric,
                            *value,
                            set(&control.key, layer_core::EffectValue::Number(*value)),
                            properties.enabled,
                            settings, platform, l,
                        ));
                    }
                    (PropertyKind::Choice { options }, layer_core::EffectValue::Choice(current)) => {
                        for (i, option) in options.iter().enumerate() {
                            let mut item = entry(
                                command_text(l, MessageId::COMMANDS_PROPERTY_CHOICE, &[("label", label.to_string()), ("option", option.to_string())]),
                                l.text(MessageId::COMMANDS_LAYER_PROPERTIES),
                                set(&control.key, layer_core::EffectValue::Choice(i as u32)),
                                properties.enabled,
                                Some(i as u32 == *current),
                                (settings, platform, l),
                            );
                            item.descriptor.description = context.clone();
                            entries.push(item);
                        }
                    }
                    (PropertyKind::Toggle, layer_core::EffectValue::Toggle(on)) => {
                        let mut item = entry(
                            &label,
                            l.text(MessageId::COMMANDS_LAYER_PROPERTIES),
                            set(&control.key, layer_core::EffectValue::Toggle(!on)),
                            properties.enabled,
                            Some(*on),
                            (settings, platform, l),
                        );
                        item.descriptor.id = format!("layer_property.{}", control.key);
                        item.descriptor.description = context;
                        entries.push(item);
                    }
                    _ => {}
                }
            }
        }
        if let Some(workspace) = &self.managed_workspace {
            let switchable = self.require_workspace_idle().is_ok();
            for choice in &workspace.choices {
                let current = choice.id == workspace.id;
                let mut item = entry(
                    &choice.name,
                    l.text(MessageId::COMMANDS_WORKSPACES),
                    UiAction::WorkspaceManager {
                        command: WorkspaceCommand::Switch { id: choice.id.clone() },
                    },
                    switchable || current,
                    Some(current),
                    (settings, platform, l),
                );
                item.descriptor.description = l.text(MessageId::COMMANDS_SWITCH_TO_THIS_WORKSPACE).to_string();
                entries.push(item);
            }
        }
        for (slot, _) in crate::color::PAINT_SLOTS {
            let label = l.text(match slot {
                ColorSlot::Foreground => MessageId::COMMANDS_FOREGROUND_COLOR,
                ColorSlot::Background => MessageId::COMMANDS_BACKGROUND_COLOR,
                ColorSlot::Transparent => MessageId::COMMANDS_TRANSPARENT_PAINT,
                ColorSlot::Temporary => MessageId::COMMANDS_TEMPORARY_COLOR,
            });
            let mut item = entry(
                label,
                l.text(MessageId::COMMANDS_COLOR),
                UiAction::Color { action: ColorAction::Select { slot } },
                idle,
                Some(self.state.colors.slot == slot),
                (settings, platform, l),
            );
            item.descriptor.description = l.text(MessageId::COMMANDS_PAINT_WITH_THIS_COLOR).to_string();
            entries.push(item);
        }
        for (label, action) in [
            (l.text(MessageId::COMMANDS_SWAP_FOREGROUND_AND_BACKGROUND).to_string(), ColorAction::Swap),
            (l.text(MessageId::COMMANDS_BLACK).to_string(), ColorAction::QuickColor { white: false }),
            (l.text(MessageId::COMMANDS_WHITE).to_string(), ColorAction::QuickColor { white: true }),
        ] {
            entries.push(entry(
                label,
                l.text(MessageId::COMMANDS_COLOR),
                UiAction::Color { action },
                idle,
                None,
                (settings, platform, l),
            ));
        }
        let mut pan = entry(
            l.text(MessageId::COMMANDS_PAN_WHILE_HELD),
            l.text(MessageId::COMMANDS_NAVIGATION),
            UiAction::Invoke {
                command: CommandId::Hand,
            },
            true,
            None,
            (settings, platform, l),
        );
        pan.descriptor.id = "canvas.pan".into();
        pan.descriptor.description =
            l.text(MessageId::COMMANDS_TEMPORARILY_PAN_THE_VIEW_RELEASE_TO_RETURN_TO_THE_TOOL).to_string();
        pan.descriptor.shortcut = settings.shortcut_label_localized("canvas.pan", platform, l);
        pan.action = None;
        entries.push(pan);
        let definitions = crate::shortcuts::definitions(platform);
        let bound = |id: &str| {
            !settings.keys(id).is_empty()
                || crate::GESTURE_TRIGGERS.iter().any(|t| settings.gesture_binding(t.id) == id)
        };
        for (definition, _) in definitions {
            let momentary = matches!(definition.action, crate::shortcuts::ShortcutAction::Momentary { .. });
            match &definition.action {
                crate::shortcuts::ShortcutAction::Hold { action } | crate::shortcuts::ShortcutAction::Momentary { action }
                    if bound(&definition.id) =>
                {
                    let target = definitions
                        .iter()
                        .find(|(d, _)| Some(&d.id) == definition.target.as_ref())
                        .map_or_else(String::new, |(d, _)| d.label.resolve(l));
                    let enabled = match **action {
                        UiAction::Invoke { command } => self.command(command).enabled,
                        _ => true,
                    };
                    let reason = (!enabled).then(|| self.action_disabled_reason(action));
                    let mut held = entry(definition.label.resolve(l), l.text(MessageId::COMMANDS_CANVAS), (**action).clone(), enabled, None, (settings, platform, l));
                    held.descriptor.disabled_reason = reason;
                    held.descriptor.id = definition.id.clone();
                    held.descriptor.description = if momentary {
                        command_text(l, MessageId::COMMANDS_MOMENTARY_HELP, &[("target", target.to_string())])
                    } else {
                        command_text(l, MessageId::COMMANDS_HOLD_HELP, &[("target", target.to_string())])
                    };
                    held.descriptor.shortcut = settings.shortcut_label_localized(&definition.id, platform, l);
                    held.action = None;
                    entries.push(held);
                }
                crate::shortcuts::ShortcutAction::Action { action }
                    if matches!(&**action, UiAction::StepToolSetting { .. }) =>
                {
                    let enabled = matches!(&**action, UiAction::StepToolSetting { id, .. }
                        if self.step_tool_setting_target(id).is_some());
                    let mut step = entry(definition.label.resolve(l), l.text(MessageId::COMMANDS_TOOL_SETTINGS), (**action).clone(), enabled, None, (settings, platform, l));
                    step.descriptor.id = definition.id.clone();
                    entries.push(step);
                }
                _ => (),
            }
        }
        let vector_layer = self.editing_vector_layer().is_some();
        let vector_select_alias = vector_layer.then(|| {
            crate::search::normalize(&format!(
                "{} {}",
                l.text(MessageId::COMMANDS_ALIAS_VECTOR_SELECT),
                english.text(MessageId::COMMANDS_ALIAS_VECTOR_SELECT)
            ))
        });
        for entry in &mut entries {
            if let Some(alias) = &vector_select_alias
                && matches!(
                    entry.action,
                    Some(UiAction::Invoke {
                        command: CommandId::Move | CommandId::ScaleRotate
                    })
                )
            {
                entry.search = format!("{alias} {}", entry.search);
                entry.alias_search = format!("{alias} {}", entry.alias_search);
            }
            if let Some(UiAction::Effect { action: EffectAction::Insert { effect } }) = &entry.action
                && let Some(filter) = self.effect_catalog.get(effect)
            {
                entry.canonical_search = crate::search::normalize(&effects::resource_label(filter.label(), &english));
                entry.search.push(' ');
                entry.search.push_str(&entry.canonical_search);
            }
            if let Some(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel, .. } }) = &entry.action {
                entry.descriptor.label = match self.state.workspace.layout.panel(*panel) {
                    Ok(config) if matches!(&config.content, PanelContent::Toolbar { .. }) =>
                        command_text(l, MessageId::COMMANDS_TOOLBAR_LABEL, &[("label", config.title_localized(l))]),
                    _ => panel_visibility_label(l, *panel),
                };
                entry.search = crate::search::normalize(&format!("{} {}", entry.descriptor.label, entry.search));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        entries.retain(|e| seen.insert(e.descriptor.id.clone()));
        let mut labels = std::collections::BTreeMap::<String, usize>::new();
        for e in &entries {
            *labels.entry(crate::search::normalize(&e.descriptor.label)).or_default() += 1;
        }
        for e in &mut entries {
            let message = match &e.action {
                Some(UiAction::SelectBrush { .. }) => MessageId::COMMANDS_BRUSH_LABEL,
                Some(UiAction::Effect { action: EffectAction::Insert { .. } }) => MessageId::COMMANDS_FILTER_LABEL,
                _ => continue,
            };
            if labels[&crate::search::normalize(&e.descriptor.label)] > 1 {
                e.descriptor.label = command_text(l, message, &[("label", e.descriptor.label.clone())]);
                e.search = format!("{} {}", crate::search::normalize(&e.descriptor.label), e.search);
            }
        }
        // Use exactly the command's live predicate/reason even when its first
        // appearance was in a menu, and exclude the bar's own opener.
        for e in &mut entries {
            if let Some(UiAction::Invoke { command }) = e.action {
                e.descriptor.enabled = self.command_flags(command).0;
            }
            e.descriptor.disabled_reason = match &e.action {
                Some(action) if !e.descriptor.enabled => Some(self.action_disabled_reason(action)),
                Some(_) => None,
                None => e.descriptor.disabled_reason.take(),
            };
        }
        if self.command_search.focus == CommandFocus::Palette {
            let palette = self.state.color_library.active_palette().id;
            for (id, redo) in [("command.undo", false), ("command.redo", true)] {
                if let Some(e) = entries.iter_mut().find(|e| e.descriptor.id == id) {
                    e.action = Some(UiAction::Color {
                        action: ColorAction::Library {
                            action: if redo {
                                ColorLibraryAction::RedoReorder { palette }
                            } else {
                                ColorLibraryAction::UndoReorder { palette }
                            },
                        },
                    });
                    e.descriptor.label = if redo {
                        l.text(MessageId::COMMANDS_REDO_COLOR_REORDER).to_string()
                    } else {
                        l.text(MessageId::COMMANDS_UNDO_COLOR_REORDER).to_string()
                    }
                    ;
                    e.descriptor.location = l.text(MessageId::COMMANDS_PALETTE).to_string();
                    e.descriptor.description = if redo {
                        l.text(MessageId::COMMANDS_REAPPLY_THE_LAST_UNDONE_COLOR_REORDER_IN_THIS_PALETTE).to_string()
                    } else {
                        l.text(MessageId::COMMANDS_RESTORE_THE_PREVIOUS_COLOR_ORDER_IN_THIS_PALETTE).to_string()
                    }
                    ;
                    e.descriptor.enabled =
                        self.state.color_library.can_undo_reorder(palette, redo);
                    e.descriptor.disabled_reason =
                        (!e.descriptor.enabled).then(|| l.text(MessageId::COMMANDS_NO_COLOR_REORDER_TO_RESTORE).to_string());
                    e.search = crate::search::normalize(&format!("{} {}", e.descriptor.label, e.search));
                }
            }
        }
        if self.command_search.focus == CommandFocus::Text {
            for (id, label) in [
                ("command.undo", l.text(MessageId::COMMANDS_UNDO_TEXT_EDIT).to_string()),
                ("command.redo", l.text(MessageId::COMMANDS_REDO_TEXT_EDIT).to_string()),
            ] {
                if let Some(e) = entries.iter_mut().find(|e| e.descriptor.id == id) {
                    e.descriptor.label = label.clone();
                    e.descriptor.location = l.text(MessageId::COMMANDS_TEXT_EDITING).to_string();
                    e.descriptor.enabled = false;
                    e.descriptor.disabled_reason =
                        Some(l.text(MessageId::COMMANDS_CLOSE_COMMAND_SEARCH_TO_UNDO_OR_REDO_IN_THE_TEXT_FIELD).to_string());
                    e.search = crate::search::normalize(&format!("{label} {}", e.search));
                }
            }
        }
        for entry in &mut entries {
            entry.label_search = crate::search::normalize(&entry.descriptor.label);
            if entry.label_search.contains(&crate::search::normalize(&entry.descriptor.location)) {
                entry.descriptor.location.clear();
            }
        }
        entries
    }

    pub fn command_disabled_reason(&self, command: CommandId) -> Option<String> {
        (!self.command_flags(command).0).then(|| self.disabled_reason_unchecked(command).to_string())
    }

    /// The reason for a command that `command_flags` reports disabled.
    pub(super) fn disabled_reason_unchecked(&self, command: CommandId) -> Arc<str> {
        self.disabled_reason_unchecked_with(command, None)
    }

    pub(super) fn disabled_reason_unchecked_with(
        &self,
        command: CommandId,
        align: Option<super::align::AlignAvailability>,
    ) -> Arc<str> {
        let l = self.localization();
        use CommandId as C;
        if command == C::CustomizeWorkspaceUi && self.phone_layout().is_some() {
            return l.text(MessageId::WORKSPACE_PHONE_TITLE_BAR_UNAVAILABLE);
        }
        if !self.state.command_available(command) {
            return l.text(MessageId::COMMANDS_NOT_AVAILABLE_ON_THIS_PLATFORM);
        }
        if self.state.document_file.close_ready {
            return l.text(MessageId::COMMANDS_THIS_DRAWING_IS_CLOSING);
        }
        if let Some(reason) = self.object_disabled_reason(command).or_else(|| self.vector_disabled_reason(command)) {
            return reason;
        }
        if command == C::AdjustLetters && let Some(reason) = self.adjust_letters_disabled_reason() {
            return reason;
        }
        if self.workspace_read_only() && !matches!(command, C::ApplyTransform | C::CancelTransform) {
            return l.text(if self.workspace_access == crate::WorkspaceAccess::OwnerLost {
                MessageId::COMMANDS_WORKSPACE_OWNERSHIP_NEEDS_RECOVERY
            } else {
                MessageId::COMMANDS_THE_WORKSPACE_IS_STILL_LOADING
            });
        }
        if self.rendering_suspended && !Self::command_without_renderer(command) {
            return l.text(MessageId::COMMANDS_PAINTING_IS_UNAVAILABLE_SAVE_THE_DRAWING_AND_REOPEN_IT);
        }
        let gate = match command {
            command if document_action(command) => self.require_action_idle(),
            C::SaveDocument | C::SaveDocumentAs => self.require_raster_snapshot(),
            C::CloseDocument => self.require_document_snapshot_idle(),
            C::ResetLayout if self.managed_workspace.is_some() => self.require_workspace_idle(),
            C::CompleteSelection | C::CancelSelection | C::RemoveSelectionPoint | C::FinishPath | C::CancelPath | C::GamutWarning | C::UndoWorkspace | C::RedoWorkspace => Ok(()),
            _ => self.require_idle(),
        };
        if let Err(reason) = gate {
            return reason.into();
        }
        let document = self.engine.document();
        let active = document.working.occurrence.and_then(|handle| document.scene().occurrence(handle));
        let paint = active.is_some_and(|l| l.kind() == LayerKind::Paint);
        let locked = document.is_locked(document.working.occurrence.unwrap_or_default());
        let mask_target = self.selection_masks.target();
        let selection = self.has_selection();
        let apply_refusal = active.and_then(|l| art_layers::apply_mask_refusal(l.kind(), self.localization()));
        let reason: Arc<str> = match command {
            C::LiquifyAdjust | C::LiquifyReset => l.text(MessageId::COMMANDS_LIQUIFY_NO_CHANGES),
            C::ExportAgain => l.text(MessageId::COMMANDS_EXPORT_FIRST),
            C::Undo => l.text(MessageId::COMMANDS_NOTHING_TO_UNDO),
            C::Redo if self.vector_paths.drafting() => l.text(MessageId::COMMAND_FINISH_PATH),
            C::Redo if self.applying_mode() => self.operation_refusal(),
            C::Redo => l.text(MessageId::COMMANDS_NOTHING_TO_REDO),
            C::UndoWorkspace | C::RedoWorkspace if self.state.customization.header_editing => {
                l.text(MessageId::COMMANDS_FINISH_CUSTOMIZING_THE_TITLE_BAR_FIRST)
            }
            C::UndoWorkspace => l.text(MessageId::COMMANDS_NO_WORKSPACE_CHANGE_TO_UNDO),
            C::RedoWorkspace => l.text(MessageId::COMMANDS_NO_WORKSPACE_CHANGE_TO_REDO),
            C::ReturnToArtwork
            | C::ResetMaskColors
            | C::SwapMaskColors
            | C::MaskOverlayProtected
            | C::FillSelectionMask
            | C::ClearSelectionMask
                if mask_target.is_none() =>
            {
                l.text(MessageId::COMMANDS_EDIT_A_SELECTION_MASK_FIRST)
            }
            C::MaskOverlayProtected | C::FillSelectionMask | C::ClearSelectionMask => {
                l.text(MessageId::COMMANDS_THIS_SELECTION_LAYER_IS_LOCKED)
            }
            C::LoadSelectionLayer | C::InvertSelectionLayer
                if !matches!(mask_target, Some(layer_core::SelectionTarget::Saved(_))) =>
            {
                l.text(MessageId::COMMANDS_EDIT_A_SELECTION_LAYER_FIRST)
            }
            C::InvertSelectionLayer => l.text(MessageId::COMMANDS_THIS_SELECTION_LAYER_IS_LOCKED),
            C::ScaleRotate
            | C::ClearLayer
            | C::Figure
            | C::Move
            | C::EditPoints
            | C::CorrectLine
            | C::Text
            | C::NewText
            | C::LassoFill
            | C::EncloseFill
            | C::PaintUnfilled
            | C::FillSelection
            | C::RepairSourceProfile
            | C::RasterizeSource
            | C::InvertLayerMask
            | C::LayerMaskEnabled
            | C::ApplyLayerMask
                if mask_target.is_some() =>
            {
                l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST)
            }
            C::EncloseFill | C::PaintUnfilled if matches!(document.working.target, Some(layer_core::authored::SourceTarget::Coverage(_))) => {
                l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_FIRST)
            }
            C::InvertLayerMask | C::LayerMaskEnabled | C::ApplyLayerMask | C::EditLayerMask
                if active.is_none_or(|l| l.mask.is_none()) =>
            {
                l.text(MessageId::COMMANDS_THE_LAYER_HAS_NO_MASK)
            }
            C::EditLayerMask => l.text(MessageId::COMMANDS_ALREADY_EDITING_THE_LAYER_MASK),
            C::EditLayerContent => l.text(MessageId::COMMANDS_ALREADY_EDITING_THE_LAYER_CONTENT),
            C::PlacementOriginalSize => l.text(MessageId::COMMANDS_ORIGINAL_SIZE_SELECT_IMAGES),
            C::Reselect if selection => l.text(MessageId::COMMANDS_DESELECT_BEFORE_RESTORING_THE_PREVIOUS_SELECTION),
            C::Reselect => l.text(MessageId::COMMANDS_NO_PREVIOUS_SELECTION_TO_RESTORE),
            C::Deselect | C::InvertSelection | C::FillSelection | C::SaveSelectionLayer if !selection => {
                l.text(MessageId::COMMANDS_CREATE_A_SELECTION_FIRST)
            }
            C::DeleteLayer if self.selection_masks.quick() => l.text(MessageId::COMMANDS_LEAVE_QUICK_MASK_FIRST),
            C::DeleteLayer => {
                return document
                    .delete_layers_edit(&[document.working.occurrence.unwrap_or_default()])
                    .err()
                    .map_or(l.text(MessageId::COMMANDS_THIS_LAYER_CAN_T_BE_DELETED), |e| layer_error(e, l));
            }
            C::SdrRendition | C::PreviewSdr if !document.composition().color.depth.is_float() => {
                l.text(MessageId::COMMANDS_REQUIRES_A_HIGH_DYNAMIC_RANGE_DRAWING)
            }
            C::PreviewSdr if !self.state.hdr_display_available() => l.text(MessageId::COMMANDS_REQUIRES_A_HIGH_DYNAMIC_RANGE_DISPLAY),
            C::PreviewSdr => l.text(MessageId::COMMANDS_TURN_OFF_SOFT_PROOFING_AND_THE_GAMUT_WARNING_FIRST),
            C::GamutWarning => l.text(MessageId::COMMANDS_SET_UP_SOFT_PROOFING_FIRST),
            C::ResetLayout if self.managed_workspace.is_some() => l.text(MessageId::COMMANDS_THE_LAYOUT_ALREADY_MATCHES_ITS_STARTING_STATE),
            C::RepairSourceProfile | C::RasterizeSource if document.working.target.is_some_and(layer_core::SourceTarget::is_coverage) => l.text(MessageId::COMMANDS_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST),
            C::RepairSourceProfile | C::RasterizeSource => {
                let target = if command == C::RepairSourceProfile { self.active_source_use() } else { document.working.occurrence.map(source_edit::SourceUse::Paint) };
                target.and_then(|t| self.source_lock_refusal(t)).unwrap_or_else(|| l.text(MessageId::COMMANDS_SELECT_AN_UNLOCKED_PHOTO_OR_IMAGE))
            }
            C::RasterizeLayer | C::ConvertToObject => self.conversion_refusal(command).unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::ApplyTransform | C::ResetTransform | C::EdgeRefine | C::EdgeKeep | C::EdgeRemove | C::EdgeRemoveFringe | C::EdgeViewOriginal
            | C::EdgeViewOverlay | C::EdgeViewBelow | C::EdgeViewBlack | C::EdgeViewWhite | C::EdgeViewMask if self.edge_apply_pending() => l.text(MessageId::REFINE_EDGE_APPLYING),
            C::ApplyTransform if self.region_tools.applying_transform() || self.content_bounds.baking() => l.text(MessageId::COMMANDS_APPLYING_THE_TRANSFORM),
            C::TransformPerspective if self.operation.transforming() => l.text(MessageId::COMMANDS_CHOOSE_DISTORT_FIRST),
            C::TransformUniform if self.operation.transforming() => l.text(MessageId::COMMANDS_CHOOSE_SCALE_FIRST),
            C::ApplyTransform
            | C::CancelTransform
            | C::TransformFlipHorizontal
            | C::TransformFlipVertical
            | C::TransformRotateLeft
            | C::TransformRotateRight
            | C::ResetTransform
            | C::TransformFree
            | C::TransformUniform
            | C::TransformPerspective => l.text(MessageId::COMMANDS_START_A_TRANSFORM_FIRST),
            C::TransformDistort | C::TransformWarp if self.operation.outline() => l.text(crate::session::operation::OUTLINE_AFFINE),
            C::TransformNearest | C::TransformBilinear | C::TransformBicubic if self.operation.outline() => {
                l.text(crate::session::operation::OUTLINE_PIXELS)
            }
            C::TransformWarp if self.operation.placing() => l.text(MessageId::COMMANDS_TRANSFORM_SINGLE_WARP),
            C::TransformWarp => l.text(MessageId::COMMANDS_START_A_TRANSFORM_FIRST),
            C::WarpSplitVertical | C::WarpSplitHorizontal | C::WarpSplitCross if self.warp_cells().is_some() => l.text(MessageId::COMMANDS_WARP_SPLIT_LIMIT),
            C::WarpGridThree | C::WarpGridFour | C::WarpGridFive if self.warp_cells().is_some() => l.text(MessageId::COMMANDS_WARP_RESET_GRID),
            C::WarpGridThree | C::WarpGridFour | C::WarpGridFive | C::WarpSplitVertical | C::WarpSplitHorizontal | C::WarpSplitCross
            | C::WarpSelectPoints | C::WarpResetGrid => l.text(MessageId::COMMANDS_CHOOSE_WARP_FIRST),
            C::TransformNearest | C::TransformBilinear | C::TransformBicubic | C::TransformLanczos => l.text(MessageId::COMMANDS_START_A_TRANSFORM_FIRST),
            C::TransformDistort => l.text(MessageId::COMMANDS_START_A_TRANSFORM_FIRST),
            C::ColorMixOklab | C::ColorMixLinear | C::ColorMixClassic | C::ColorMixPaint => l.text(MessageId::COMMANDS_PAINT_MIXING_UNAVAILABLE),
            C::TaperAuto | C::TaperOff | C::TaperFixed | C::TaperProportional => l.text(MessageId::COMMANDS_TAPER_UNAVAILABLE),
            C::SnapRulers | C::DeleteRuler | C::PauseRuler | C::CenterRuler if !self.rulers.visible => l.text(MessageId::COMMANDS_SHOW_RULERS_FIRST),
            C::DeleteRuler | C::PauseRuler => l.text(MessageId::COMMANDS_SELECT_A_RULER_FIRST),
            C::CenterRuler => l.text(MessageId::COMMANDS_SELECT_A_CENTERED_GUIDE_FIRST),
            C::CompleteSelection
                if self.layer_interaction.tool
                    != (LayerCanvasTool::Selection { kind: SelectionTool::Polygon }) =>
            {
                l.text(MessageId::COMMANDS_USE_THE_POLYGON_SELECTION_TOOL)
            }
            C::CompleteSelection => l.text(MessageId::COMMANDS_PLACE_AT_LEAST_THREE_POINTS_FIRST),
            C::CancelSelection => l.text(MessageId::COMMANDS_NO_SELECTION_PATH_TO_CANCEL),
            C::RemoveSelectionPoint => l.text(MessageId::COMMANDS_PLACE_A_POLYGON_POINT_FIRST),
            C::UseReferenceBelow => self.use_reference_below_reason().unwrap_or_else(|| l.text(super::notices::NO_REFERENCE_BELOW)),
            C::ClearSelected | C::ClearOutside => self.clear_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::CopySelectionToLayer | C::CutSelectionToLayer => {
                self.selection_to_layer_refusal(command == C::CutSelectionToLayer).unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET))
            }
            C::DiscardPaintEdits => self.discard_paint_edits_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::MergeDown | C::MergeGroup | C::MergeVisible | C::FlattenImage | C::StampVisible => {
                super::merges::merge_kind(document, command).and_then(|kind| self.merge_refusal(kind)).unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET))
            }
            C::BlendPerceptual | C::BlendLinear => self.blending_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::NewDodgeBurnLayer => self.dodge_burn_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::FrequencySeparation => self.separation_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::CanvasSize
            | C::ImageSize
            | C::RotateImageLeft
            | C::RotateImageRight
            | C::RotateImage180
            | C::FlipImageHorizontal
            | C::FlipImageVertical
            | C::Trim
            | C::RevealAll => self.canvas_geometry_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::Crop if self.operation.transforming() => l.text(MessageId::COMMANDS_APPLY_OR_CANCEL_THE_TRANSFORM_FIRST),
            C::Crop => self.canvas_geometry_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::CropRatioFree
            | C::CropRatioOriginal
            | C::CropRatioSquare
            | C::CropRatioFourFive
            | C::CropRatioTwoThree
            | C::CropRatioFiveSeven
            | C::CropRatioSixteenNine
            | C::CropSwapOrientation
            | C::CropOverlayThirds
            | C::CropOverlayGrid
            | C::CropOverlayDiagonal
            | C::CropOverlayGolden
            | C::CropCycleOverlay
            | C::CropStraighten
            | C::CropDeleteCroppedPixels
            | C::CropFitContent => l.text(MessageId::COMMANDS_CHOOSE_THE_CROP_TOOL_FIRST),
            C::StraightenToGuide => self.straighten_to_guide_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::CropCanvasToSelection => self.crop_to_selection_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::EdgeRemoveFringe => self.edge_fringe_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::EdgeRefine | C::EdgeKeep | C::EdgeRemove | C::EdgeViewOriginal | C::EdgeViewOverlay | C::EdgeViewBelow | C::EdgeViewBlack
            | C::EdgeViewWhite | C::EdgeViewMask => l.text(MessageId::COMMANDS_REFINE_EDGE_FIRST),
            C::GrowSelection | C::ShrinkSelection | C::FeatherSelection | C::BorderSelection | C::SmoothSelection | C::RefineEdge => {
                self.refine_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET))
            }
            C::TransformSelectionOutline => self.outline_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::Copy | C::Cut | C::CopyMerged | C::CopyPixels | C::PasteImage | C::PasteAsNewImage | C::PasteInPlace | C::PasteAtView | C::PasteAtCursor | C::PasteInto if self.state.document_file.busy => {
                l.text(MessageId::COMMANDS_WAIT_FOR_THE_CURRENT_FILE_OPERATION)
            }
            C::Copy | C::Cut | C::CopyMerged | C::CopyPixels => self.copy_refusal(command).unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::PasteImage | C::PasteInPlace | C::PasteAtView | C::PasteAtCursor => self.paste_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::PasteInto => self.paste_into_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::MaskSelection if self.engine.document().working.selection.is_none() => l.text(MessageId::COMMANDS_MAKE_A_SELECTION_FIRST),
            C::MaskSelection if document.working.occurrence.is_some_and(|h| layer_core::paper::is_paper_layer(document.scene(), h)) => l.text(MessageId::COMMANDS_PAPER_CANNOT_HAVE_A_MASK),
            C::ApplyLayerMask if apply_refusal.is_some() => apply_refusal.unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::ApplyLayerMask if active.and_then(|l| l.mask.as_ref()).is_some_and(|m| !m.enabled) => {
                l.text(MessageId::COMMANDS_ENABLE_THE_MASK_BEFORE_APPLYING_IT)
            }
            C::MaskSelection => l.text(MessageId::COMMANDS_SELECT_AN_UNLOCKED_ARTWORK_LAYER),
            C::SelectionVisible => l.text(MessageId::COMMANDS_CHOOSE_A_SELECTION_TOOL_FIRST),
            C::SelectionEditing | C::SelectionReference => l.text(MessageId::COMMANDS_CHOOSE_A_SELECTION_OR_RETOUCHING_TOOL_FIRST),
            C::SelectionSnap => l.text(self.snap_refusal_with(self.layer_interaction.tool.selection_tool()).unwrap_or(MessageId::COMMANDS_CHOOSE_A_SELECTION_TOOL_FIRST)),
            C::CloneSourceArm | C::CloneAligned | C::CloneFlipHorizontal | C::CloneFlipVertical | C::CloneResetOffset
                if self.state.brush.tool == Tool::SpotHeal && self.retouching() =>
            {
                l.text(MessageId::COMMANDS_SPOT_HEALING_FINDS_ITS_OWN_SOURCE)
            }
            C::CloneSourceArm | C::CloneAligned | C::CloneFlipHorizontal | C::CloneFlipVertical => {
                l.text(MessageId::COMMANDS_CHOOSE_A_RETOUCHING_TOOL_FIRST)
            }
            C::CloneResetOffset if self.retouching() => l.text(MessageId::COMMANDS_CLONE_AN_ALIGNED_STROKE_FIRST),
            C::CloneResetOffset => l.text(MessageId::COMMANDS_CHOOSE_A_RETOUCHING_TOOL_FIRST),
            C::ZoomIn => l.text(MessageId::COMMANDS_ALREADY_AT_THE_MAXIMUM_ZOOM),
            C::ZoomOut => l.text(MessageId::COMMANDS_ALREADY_AT_THE_MINIMUM_ZOOM),
            C::EditLastStroke => l.text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH),
            _ if self.operation.active() => self.operation_refusal(),
            _ if self.state.document_file.busy => l.text(MessageId::COMMANDS_WAIT_FOR_THE_CURRENT_FILE_OPERATION),
            C::AlignLeft | C::AlignCenter | C::AlignRight | C::AlignTop | C::AlignMiddle | C::AlignBottom
            | C::SpaceEvenlyAcross | C::SpaceEvenlyDown => {
                self.align_disabled_reason(command, align).unwrap_or_else(|| l.text(MessageId::COMMANDS_ALIGN_SELECT_ITEMS))
            }
            _ if locked => l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED),
            C::TransformAgain => self.transform_again_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_APPLY_OR_CANCEL_THE_TRANSFORM_FIRST)),
            C::TransformSnapping => l.text(MessageId::COMMANDS_START_A_TRANSFORM_FIRST),
            C::ScaleRotate if self.defers(&UiAction::Invoke { command }) => l.text(MessageId::COMMANDS_WAIT_FOR_CURRENT_EDIT),
            C::ScaleRotate => self.transform_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_SELECT_UNLOCKED_PAINT_CONTENT_OR_A_LAYER_MASK)),
            C::ClearLayer => self.clear_layer_refusal().unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET)),
            C::FillSelection if !paint => l.text(MessageId::COMMANDS_SELECT_A_PAINT_LAYER),
            C::FillSelection if document.working.target.is_some_and(layer_core::SourceTarget::is_coverage) => l.text(MessageId::COMMANDS_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST),
            C::FillSelection | C::ApplyLayerMask if document.working.occurrence.is_some_and(|h| document.is_pixels_locked(h)) => {
                let (lock, holder) = document.pixels_lock_holder(document.working.occurrence.unwrap()).unwrap();
                super::notices::lock_holder_text(document, lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l)
            }
            C::BringToFront | C::BringForward | C::SendBackward | C::SendToBack | C::JoinPaths | C::ClosePath | C::SplitPath | C::ReversePath
            | C::MakeCompoundPath | C::ReleaseCompoundPath | C::GroupObjects | C::UngroupObjects => l.text(MessageId::COMMANDS_SELECT_PATHS_ON_A_VECTOR_LAYER),
            C::FinishPath | C::CancelPath => l.text(MessageId::COMMANDS_DRAW_PATHS_ON_A_VECTOR_LAYER),
            C::RaiseLayer | C::LowerLayer => match self.layer_step_edit(command == C::RaiseLayer).err() {
                Some(layer_core::DocumentError::InvalidLayerOperation("Invalid layer position")) => l.text(if command == C::RaiseLayer {
                    MessageId::COMMANDS_THE_LAYER_IS_ALREADY_AT_THE_TOP
                } else { MessageId::COMMANDS_THE_LAYER_IS_ALREADY_AT_THE_BOTTOM }),
                Some(error) => layer_error(error, l),
                None => l.text(MessageId::COMMANDS_UNAVAILABLE_FOR_THE_SELECTED_LAYERS),
            },
            _ => l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET),
        };
        reason
    }

    fn action_disabled_reason(&self, action: &UiAction) -> String {
        let action = action.unscoped();
        let l = self.localization();
        if let UiAction::Invoke { command } = action
            && let Some(reason) = self.command_disabled_reason(*command)
        {
            return reason;
        }
        let gate = match action {
            UiAction::WorkspaceManager { .. } | UiAction::Customize { .. } => self.require_workspace_idle(),
            UiAction::Layer { .. } | UiAction::Selection { .. } | UiAction::Effect { .. } => self.require_document_idle(),
            _ => self.require_idle(),
        };
        if let Err(reason) = gate {
            return reason;
        }
        let document = self.engine.document();
        let roots = document.layer_roots(self.selected_layers());
        let apply_mask_refusal = document
            .scene().occurrence(document.working.occurrence.unwrap_or_default())
            .and_then(|l| art_layers::apply_mask_refusal(l.kind(), self.localization()));
        let reason = match action {
            UiAction::Selection { action: SelectionAction::QuickSelection } => self.snap_refusal_with(Some(SelectionTool::Brush)).map(|reason| l.text(reason).to_string()),
            UiAction::Selection { action: SelectionAction::MagneticLasso } => self.snap_refusal_with(Some(SelectionTool::Polygon)).map(|reason| l.text(reason).to_string()),
            UiAction::Layer { action: LayerAction::GroupSelected } => {
                document.group_layers_edit(&roots, layer_core::LayerBlend::Normal, "").err().map(|e| layer_error(e, l).to_string())
            }
            UiAction::Layer { action: LayerAction::Ungroup { id } } => {
                super::occurrence_handle(*id).ok().and_then(|h| document.ungroup_layer_edit(h).err()).map(|e| layer_error(e, l).to_string())
            }
            UiAction::Layer { action: LayerAction::DeleteSelected } => {
                self.layer_deletion_edit(self.selected_layers()).err().map(|e| layer_error(e, l).to_string())
            }
            UiAction::Layer { action: LayerAction::Delete { id } } => {
                super::occurrence_handle(*id).ok().and_then(|h| self.layer_deletion_edit(&[h].into()).err()).map(|e| layer_error(e, l).to_string())
            }
            UiAction::Layer {
                action:
                    LayerAction::MaskSelection { .. }
                    | LayerAction::FillSelection
                    | LayerAction::InvertSelection
                    | LayerAction::Deselect,
            }
            | UiAction::Selection { .. }
                if document.working.selection.is_none() && self.current_selection().is_none() =>
            {
                Some(l.text(MessageId::COMMANDS_CREATE_A_SELECTION_FIRST).to_string())
            }
            UiAction::Layer { action: LayerAction::AddMask { id, .. } | LayerAction::PasteMask { id } | LayerAction::MaskSelection { id, .. } }
                if occurrence_handle(*id).is_ok_and(|handle| layer_core::paper::is_paper_layer(document.scene(), handle)) =>
            {
                Some(l.text(MessageId::COMMANDS_PAPER_CANNOT_HAVE_A_MASK).to_string())
            }
            UiAction::Layer { action: LayerAction::PasteMask { id } }
                if occurrence_handle(*id).is_ok_and(|handle| self.copied_mask_use(handle).is_err()) =>
                occurrence_handle(*id).ok().and_then(|handle| self.copied_mask_use(handle).err()),
            UiAction::Layer { action: LayerAction::CopyMask { .. } | LayerAction::ApplyMask { .. } }
                if document.working.occurrence.and_then(|handle| document.scene().occurrence(handle)).is_some_and(|l| l.mask.is_none()) =>
            {
                Some(l.text(MessageId::COMMANDS_THE_LAYER_HAS_NO_MASK).to_string())
            }
            UiAction::Layer { action: LayerAction::ApplyMask { .. } } if apply_mask_refusal.is_some() => {
                apply_mask_refusal.map(|reason| reason.to_string())
            }
            UiAction::Layer { action: LayerAction::ReferenceSelection } => {
                Some(l.text(MessageId::COMMANDS_MARK_LAYERS_AS_REFERENCES_FIRST).to_string())
            }
            UiAction::StepToolSetting { id, .. } if self.step_tool_setting_target(id).is_none() => {
                Some(command_text(l, MessageId::COMMANDS_SETTING_UNAVAILABLE, &[("setting", id.to_string())]))
            }
            UiAction::Effect { .. } if self.selection_masks.target().is_some() || document.working.target.is_some_and(layer_core::SourceTarget::is_coverage) => {
                Some(l.text(MessageId::COMMANDS_RETURN_TO_THE_ARTWORK_BEFORE_APPLYING_A_FILTER).to_string())
            }
            UiAction::Layer { .. } | UiAction::Effect { .. } | UiAction::Selection { .. }
                if document.is_locked(document.working.occurrence.unwrap_or_default()) =>
            {
                Some(l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string())
            }
            _ => None,
        };
        reason.unwrap_or_else(|| l.text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string())
    }
    pub(super) fn refresh_command_search_localization(&mut self) {
        if self.state.command_search.is_none() { return; }
        self.command_search.entries = self.catalog_entries();
        let view = self.state.command_search.as_mut().unwrap();
        let descriptor = |id: &str| self.command_search.entries.iter().find(|entry| entry.descriptor.id == id).map(|entry| entry.descriptor.clone());
        let target = view.target().map(|entry| entry.id.clone());
        view.results = view.results.iter().filter_map(|entry| descriptor(&entry.id)).collect();
        view.selected = target.and_then(|id| view.results.iter().position(|entry| entry.id == id));
        if let Some(parameter) = &mut view.parameter
            && let Some(mut current) = descriptor(&parameter.id) {
            current.parameter = parameter.parameter.clone();
            *parameter = current;
        }
        if let Some(error) = &self.command_search.error_copy {
            view.error = match error {
                CommandSearchError::Numeric(error) => Some(error.message(&self.state.localization)),
                CommandSearchError::Message(message) => Some(self.state.localization.text(*message).to_string()),
                CommandSearchError::Disabled(id) => descriptor(id).and_then(|entry| entry.disabled_reason),
            };
        }
        view.refresh_detail();
    }

    pub(super) fn toggle_command_search(&mut self) -> Result<u32, String> {
        if self.close_command_search() { return Ok(0); }
        self.require_idle()?;
        let closed = if self.phone_layout().is_some() {
            self.close_phone_sheets_except(Some(crate::PhoneSheetKind::CommandSearch))
        } else {
            0
        };
        self.command_search.entries = self.catalog_entries();
        self.command_search.epoch = self.state.document_file.epoch;
        self.interaction.keys.clear();
        self.interaction.navigation = None;
        self.state.command_search = Some(CommandSearchView::default());
        self.search_commands(String::new());
        Ok(closed)
    }

    fn close_command_search(&mut self) -> bool {
        self.command_search.entries.clear();
        self.state.command_search.take().is_some()
    }

    fn highlight_result(&mut self, index: usize) {
        self.command_search.error_copy = None;
        let view = self.state.command_search.as_mut().unwrap();
        view.selected = Some(index);
        view.error = None;
    }

    fn fail_result(&mut self, index: Option<usize>, error: String) {
        let view = self.state.command_search.as_mut().unwrap();
        view.selected = index.or(view.selected);
        view.error = Some(error);
    }

    fn opening_results(&self) -> Vec<CommandDescriptor> {
        let usable = |id: &str| {
            let entry = self.command_search.entries.iter().find(|entry| entry.descriptor.id == id)?;
            (entry.action.is_some() && entry.descriptor.enabled).then(|| entry.descriptor.clone())
        };
        let recent: Vec<_> = self.command_search.recent.iter().filter_map(|id| usable(id)).collect();
        if !recent.is_empty() { return recent; }
        ["command.undo", "command.fit_canvas", "command.save_document", "command.settings", "command.keyboard_shortcuts"]
            .into_iter().filter_map(usable).collect()
    }

    fn matching_results(&self, terms: &str) -> Vec<CommandDescriptor> {
        let brush_query = crate::search::normalize(&CommandId::DrawingBrush.localized_label(self.localization()));
        let brush_category_query = crate::search::normalize(&self.localization().text(MessageId::COMMANDS_BRUSHES));
        let brushes_hidden = matches!(terms, "brush" | "brushes") || terms == brush_query || terms == brush_category_query;
        let mut matches: Vec<_> = self
            .command_search
            .entries
            .iter()
            .filter(|entry| entry.action.is_some() && entry.descriptor.id != "command.search_commands"
                && (entry.descriptor.enabled || entry.descriptor.id != "command.selection_snap")
                && !(brushes_hidden && entry.category == EntryCategory::Brushes))
            .filter_map(|entry| {
                let (kind, score) = [&entry.label_search, &entry.canonical_search, &entry.alias_search].into_iter()
                    .filter_map(|name| search_match(terms, name, &entry.search)).max()?;
                Some((kind, score, &entry.descriptor))
            })
            .collect();
        if matches.iter().any(|(kind, ..)| *kind != MatchKind::Loose) {
            matches.retain(|(kind, ..)| *kind != MatchKind::Loose);
        }
        matches.sort_by(|(a_kind, a_score, ad), (b_kind, b_score, bd)| {
            b_kind.cmp(a_kind)
                .then_with(|| bd.enabled.cmp(&ad.enabled))
                .then_with(|| b_score.cmp(a_score))
                .then_with(|| {
                    bd.id
                        .starts_with("command.")
                        .cmp(&ad.id.starts_with("command."))
                })
                .then_with(|| ad.label.cmp(&bd.label))
                .then_with(|| ad.id.cmp(&bd.id))
        });
        matches.into_iter().take(COMMAND_SEARCH_RESULT_LIMIT).map(|(.., d)| d.clone()).collect()
    }

    fn search_commands(&mut self, query: String) {
        self.command_search.error_copy = None;
        let terms = crate::search::normalize(&query);
        let terms = terms.trim();
        let results = if terms.is_empty() { self.opening_results() } else { self.matching_results(terms) };
        if let Some(view) = &mut self.state.command_search {
            view.selected = (!terms.is_empty() && !results.is_empty()).then_some(0);
            view.results = results;
            view.query = query;
            view.error = None;
            view.parameter = None;
            view.refresh_detail();
        }
    }

    fn resolve_catalog_action(&mut self, id: &str, value: Option<String>) -> Result<UiAction, String> {
        let l = self.localization().clone();
        self.command_search.error_copy = None;
        let entry = self
            .catalog_entries()
            .into_iter()
            .find(|e| e.descriptor.id == id)
            .ok_or_else(|| {
                self.command_search.error_copy = Some(CommandSearchError::Message(MessageId::COMMANDS_THIS_COMMAND_IS_NO_LONGER_AVAILABLE));
                l.text(MessageId::COMMANDS_THIS_COMMAND_IS_NO_LONGER_AVAILABLE).to_string()
            })?;
        if !entry.descriptor.enabled {
            self.command_search.error_copy = Some(CommandSearchError::Disabled(entry.descriptor.id));
            return Err(entry.descriptor.disabled_reason.unwrap_or_default());
        }
        let mut action = entry.action.ok_or_else(|| {
            self.command_search.error_copy = Some(CommandSearchError::Message(MessageId::COMMANDS_THIS_COMMAND_REQUIRES_A_HELD_INPUT));
            l.text(MessageId::COMMANDS_THIS_COMMAND_REQUIRES_A_HELD_INPUT).to_string()
        })?;
        if let Some(parameter) = entry.descriptor.parameter {
            let text = value.ok_or_else(|| {
                self.command_search.error_copy = Some(CommandSearchError::Message(MessageId::COMMANDS_ENTER_A_VALUE_FOR_THIS_COMMAND));
                l.text(MessageId::COMMANDS_ENTER_A_VALUE_FOR_THIS_COMMAND).to_string()
            })?;
            let number = parameter
                .numeric
                .resolve(
                    parameter.value as f64,
                    NumericOperation::Expression { text },
                ).map_err(|reason| {
                    let message = reason.message(&l);
                    self.command_search.error_copy = Some(CommandSearchError::Numeric(reason));
                    message
                })?
                .value as f32;
            match &mut action {
                UiAction::SetToolSetting { value, .. } => *value = number,
                UiAction::Effect { action: EffectAction::Set { value, .. } } => {
                    *value = layer_core::EffectValue::Number(number)
                }
                _ => {}
            }
        }
        Ok(action)
    }

    #[cfg(test)]
    pub(super) fn execute_catalog_command(&mut self, id: &str, value: Option<String>) -> Result<UiChange, String> {
        let action = self.resolve_catalog_action(id, value)?;
        self.dispatch(action)
    }

    pub(super) fn command_search_action(
        &mut self,
        action: CommandSearchAction,
    ) -> Result<UiChange, String> {
        let l = self.localization().clone();
        use CommandSearchAction as A;
        if let A::Focus { focus } = action {
            self.set_command_focus(focus);
            return Ok(self.changed(0, false));
        }
        if matches!(action, A::Close) {
            self.close_command_search();
            return Ok(self.changed(regions::COMMAND_SEARCH, false));
        }
        if self.state.command_search.is_none() {
            return Ok(UiChange::default());
        }
        if self.command_search.epoch != self.state.document_file.epoch {
            return Err(l.text(MessageId::COMMANDS_THIS_COMMAND_SEARCH_BELONGS_TO_A_PREVIOUS_DRAWING).to_string());
        }
        if let A::Dismiss { search_focused, text } = action {
            let parameter = self.state.command_search.as_ref().unwrap().parameter.is_some();
            return self.command_search_action(match crate::dialog_escape(parameter, search_focused && !parameter, !text.is_empty()) {
                crate::DialogEscape::Back => A::Back,
                crate::DialogEscape::ClearSearch => A::Query { text: String::new() },
                crate::DialogEscape::Cancel => A::Close,
            });
        }
        let search_only = matches!(&action, A::Search { .. });
        match action {
            A::Commit { text } | A::Search { text } => {
                let view = self.state.command_search.as_ref().unwrap();
                if let Some(parameter) = &view.parameter {
                    return self.command_search_action(A::Execute {
                        id: parameter.id.clone(),
                        value: Some(text),
                    });
                }
                if view.query != text {
                    self.search_commands(text.chars().take(256).collect());
                }
                let view = self.state.command_search.as_ref().unwrap();
                if let Some(target) = view.target().filter(|_| !search_only) {
                    return self.command_search_action(A::Execute {
                        id: target.id.clone(),
                        value: None,
                    });
                }
            }
            A::Query { text } => {
                // Native text changes can arrive before a serial host paints
                // the parameter step. Only Back can return to result search.
                let view = self.state.command_search.as_mut().unwrap();
                if view.parameter.is_none() {
                    self.search_commands(text.chars().take(256).collect());
                } else {
                    self.command_search.error_copy = None;
                    view.error = None;
                }
            }
            A::Move { delta } => {
                let view = self.state.command_search.as_ref().unwrap();
                let count = view.results.len() as i64;
                if count > 0 {
                    let from = view.selected.map_or(if delta > 0 { -1 } else { 0 }, |index| index as i64);
                    self.highlight_result((from + delta as i64).rem_euclid(count) as usize);
                }
            }
            A::Select { id } => {
                let view = self.state.command_search.as_ref().unwrap();
                if let Some(index) = view.results.iter().position(|d| d.id == id) {
                    self.highlight_result(index);
                }
            }
            A::Back => {
                self.command_search.error_copy = None;
                let view = self.state.command_search.as_mut().unwrap();
                if view.parameter.is_none() {
                    return self.command_search_action(A::Close);
                }
                view.parameter = None;
                view.error = None;
            }
            A::Execute { id, value } => {
                let view = self.state.command_search.as_ref().unwrap();
                let descriptor = view
                    .parameter
                    .as_ref()
                    .filter(|d| d.id == id)
                    .or_else(|| view.results.iter().find(|d| d.id == id))
                    .cloned()
                    .ok_or(l.text(MessageId::COMMANDS_CHOOSE_A_CURRENT_SEARCH_RESULT).to_string())?;
                let index = view.results.iter().position(|d| d.id == id);
                if descriptor.parameter.is_some() && descriptor.enabled && value.is_none() {
                    if let Some(index) = index { self.highlight_result(index); }
                    self.state.command_search.as_mut().unwrap().parameter = Some(descriptor);
                } else {
                    match self.resolve_catalog_action(&id, value).map(|action| self.resolve_cycle_tool(action)) {
                        Ok(action) => {
                            let previous = self.state.command_search.take();
                            match self.dispatch(action) {
                                Ok(mut change) => {
                                    self.command_search.recent.retain(|v| v != &id);
                                    self.command_search.recent.insert(0, id);
                                    self.command_search.recent.truncate(5);
                                    self.command_search.entries.clear();
                                    change.revision = self.changed(regions::COMMAND_SEARCH, false).revision;
                                    change.regions |= regions::COMMAND_SEARCH;
                                    return Ok(change);
                                }
                                Err(error) => {
                                    self.state.command_search = previous;
                                    self.fail_result(index, error);
                                }
                            }
                        }
                        Err(error) => self.fail_result(index, error),
                    }
                }
            }
            A::Close | A::Focus { .. } | A::Dismiss { .. } => unreachable!(),
        }
        if let Some(view) = &mut self.state.command_search {
            view.refresh_detail();
        }
        Ok(self.changed(regions::COMMAND_SEARCH, false))
    }
}

#[allow(clippy::too_many_arguments)]
fn parameter_entry(
    id: String,
    label: impl AsRef<str>,
    canonical_label: &str,
    category: impl AsRef<str>,
    context: impl AsRef<str>,
    numeric: &NumericControl,
    value: f32,
    action: UiAction,
    enabled: bool,
    settings: &Settings,
    platform: Platform,
    l: &Localizer,
) -> Entry {
    let label = label.as_ref();
    let category = category.as_ref();
    let context = context.as_ref();
    let mut item = entry(command_text(l, MessageId::COMMANDS_PARAMETER_LABEL, &[("label", label.to_owned())]), category, action, enabled, None, (settings, platform, l));
    item.canonical_search = crate::search::normalize(canonical_label);
    item.search.push(' ');
    item.search.push_str(&item.canonical_search);
    item.search.push_str(" set adjust");
    item.descriptor.id = id;
    // Compact toolbar readouts round to tenths, which would misstate
    // bounds such as a pressure minimum of 0.25. Keep schema precision.
    let number = |value| {
        let text = numeric
            .resolve(value, NumericOperation::Format)
            .expect("valid numeric schema")
            .edit;
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    item.descriptor.description = command_text(l, MessageId::COMMANDS_PARAMETER_HELP, &[
        ("context", context.to_owned()), ("current", number(value as f64)),
        ("minimum", number(numeric.min)), ("maximum", number(numeric.max)),
        ("unit", numeric.unit.to_string()),
        ("hasUnit", if numeric.unit.is_empty() { "no" } else { "yes" }.to_owned()),
    ]);
    item.descriptor.parameter = Some(CommandParameter {
        numeric: numeric.clone(),
        value,
        text: numeric.compact_value(value as f64),
    });
    item
}

fn layer_error(error: layer_core::DocumentError, l: &Localizer) -> Arc<str> {
    match error {
        layer_core::DocumentError::InvalidLayerOperation(message) => Arc::from(message),
        layer_core::DocumentError::ProtectedOccurrence(_) => l.text(MessageId::COMMANDS_THE_LAYER_IS_LOCKED),
        _ => l.text(MessageId::COMMANDS_UNAVAILABLE_FOR_THE_SELECTED_LAYERS),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MatchKind { Loose, Text, Name, Exact }

/// Work is bounded by a small cached catalog and a capped query; no I/O or
/// debounce.
fn search_match(query: &str, label: &str, text: &str) -> Option<(MatchKind, i32)> {
    if label.trim_end_matches('…') == query { return Some((MatchKind::Exact, 0)); }
    let terms = || query.split_whitespace();
    let edge = |character: Option<char>| character.is_none_or(|character| !character.is_alphanumeric());
    let in_name = |whole: bool| terms().all(|term| label.match_indices(term).any(|(start, _)| {
        edge(label[..start].chars().next_back()) && (!whole || edge(label[start + term.len()..].chars().next()))
    }));
    if in_name(false) {
        let length = label.chars().count() as i32;
        return Some((MatchKind::Name, i32::from(in_name(true)) * 2000 + i32::from(label.starts_with(query)) * 1000 - length));
    }
    if let Some(position) = terms().map(|term| text.find(term)).sum::<Option<usize>>() {
        return Some((MatchKind::Text, -(position as i32)));
    }
    terms().map(|term| {
        if text.contains(term) { return Some(0); }
        label.split(|character: char| !character.is_alphanumeric()).filter_map(|word| skipped_letters(term, word)).min()
    }).sum::<Option<i32>>().map(|skipped| (MatchKind::Loose, -skipped))
}

fn skipped_letters(term: &str, word: &str) -> Option<i32> {
    let mut rest = word.chars().peekable();
    if rest.peek() != term.chars().next().as_ref() { return None; }
    let skipped = term.chars().map(|letter| rest.position(|candidate| candidate == letter)).sum::<Option<usize>>()?;
    (skipped <= term.chars().count()).then_some(skipped as i32)
}

fn command_text(l: &Localizer, id: MessageId, values: &[(&str, String)]) -> String {
    let mut args = localization::FluentArgs::new();
    for (name, value) in values { args.set(*name, value.as_str()); }
    l.format(id, &args)
}

#[cfg(test)]
mod scoring_tests {
    use super::{MatchKind, search_match};
    #[test]
    fn loose_letters_count_characters_across_scripts() {
        assert_eq!(search_match("ad", "abcd", ""), search_match("一四", "一二三四", ""));
        assert_eq!(search_match("a", "abcd", ""), search_match("一", "一二三四", ""));
        assert_eq!(search_match("ab", "a1234567b", ""), None);
        assert_eq!(search_match("一二", "一三四五六七八九二", ""), None);
    }

    #[test]
    fn a_match_is_the_name_then_its_words_then_other_text_then_close_letters() {
        let kind = |query, label, text| search_match(query, label, text).map(|(kind, _)| kind);
        assert_eq!(kind("brush size", "brush size…", "brush size…"), Some(MatchKind::Exact));
        assert_eq!(kind("size br", "brush size…", "brush size…"), Some(MatchKind::Name));
        assert_eq!(kind("ink", "shrink selection…", "shrink selection… select"), Some(MatchKind::Text));
        assert_eq!(kind("erasr", "hard eraser", "hard eraser brushes"), Some(MatchKind::Loose));
        assert_eq!(kind("erasr", "decrease brush size", "decrease brush size tool settings"), None);
        assert!(search_match("paste", "paste in place", "") > search_match("paste", "pastel block", ""));
    }
}

fn panel_visibility_label(l: &Localizer, panel: Panel) -> String {
    let message = match panel {
        Panel::Toolbar => MessageId::COMMANDS_SHOW_TOOLBAR,
        Panel::Commands => MessageId::COMMANDS_SHOW_COMMANDS,
        Panel::Brushes => MessageId::COMMANDS_SHOW_BRUSHES,
        Panel::BrushSets => MessageId::COMMANDS_SHOW_BRUSH_SETS,
        Panel::FilterTypes => MessageId::COMMANDS_SHOW_FILTER_TYPES,
        Panel::SculptSets => MessageId::COMMANDS_SHOW_SCULPT_SETS,
        Panel::Tools => MessageId::COMMANDS_SHOW_TOOLS,
        Panel::ToolSettings => MessageId::COMMANDS_SHOW_TOOL_SETTINGS,
        Panel::Color => MessageId::COMMANDS_SHOW_COLOR,
        Panel::Palettes => MessageId::COMMANDS_SHOW_PALETTES,
        Panel::Sizes => MessageId::COMMANDS_SHOW_SIZES,
        Panel::Layers => MessageId::COMMANDS_SHOW_LAYERS,
        Panel::Adjustments => MessageId::COMMANDS_SHOW_ADJUSTMENTS,
        Panel::Properties => MessageId::COMMANDS_SHOW_PROPERTIES,
        Panel::Stats => MessageId::COMMANDS_SHOW_STATS,
        Panel::Navigator => MessageId::COMMANDS_SHOW_NAVIGATOR,
        Panel::Proof => MessageId::COMMANDS_SHOW_PROOF,
        Panel::CustomToolbar(_) | Panel::QuickMenuToolbar(_) => MessageId::COMMANDS_CUSTOM_TOOLBAR,
        Panel::Histogram => MessageId::COMMANDS_SHOW_HISTOGRAM,
        Panel::Waveform => MessageId::COMMANDS_SHOW_WAVEFORM,
    };
    l.text(message).to_string()
}

#[cfg(test)]
mod localization_tests {
    use super::*;
    use crate::session::test_support::{session, invoke};

    #[test]
    fn command_search_language_refresh_reprojects_disabled_error() {
        let mut session = session(Platform::Gtk);
        invoke(&mut session, CommandId::SearchCommands);
        session.command_search_action(CommandSearchAction::Query { text: "Undo".into() }).unwrap();
        session.command_search_action(CommandSearchAction::Execute { id: "command.undo".into(), value: None }).unwrap();
        let before = session.state.command_search.as_ref().unwrap().error.clone().unwrap();
        assert!(session.set_localization(Localizer::shared(UiLanguage::Japanese)));
        let view = session.state.command_search.as_ref().unwrap();
        let descriptor = view.results.iter().find(|entry| entry.id == "command.undo").unwrap();
        assert_ne!(view.error.as_ref().unwrap(), &before);
        assert_eq!(view.error, descriptor.disabled_reason);
    }

    #[test]
    fn command_search_language_refresh_retains_query_selection_recents_and_numeric_error() {
        let mut session = session(Platform::Gtk);
        invoke(&mut session, CommandId::SearchCommands);
        session.command_search_action(CommandSearchAction::Query { text: "size".into() }).unwrap();
        let entry = session.command_search.entries.iter().find(|entry| entry.descriptor.id == "tool_setting.size").unwrap().descriptor.clone();
        session.command_search_action(CommandSearchAction::Select { id: entry.id.clone() }).unwrap();
        session.command_search_action(CommandSearchAction::Execute { id: entry.id.clone(), value: None }).unwrap();
        session.command_search_action(CommandSearchAction::Execute { id: entry.id.clone(), value: Some("１２＋".into()) }).unwrap();
        session.command_search.recent = vec!["command.fit_canvas".into()];
        let before = session.state.command_search.clone().unwrap();
        let selected = before.target().unwrap().id.clone();
        let epoch = session.command_search.epoch;
        assert!(session.set_localization(Localizer::shared(UiLanguage::Japanese)));
        let after = session.state.command_search.as_ref().unwrap();
        assert_eq!(after.query, before.query);
        assert_eq!(after.target().unwrap().id, selected);
        assert_ne!(after.parameter.as_ref().unwrap().label, before.parameter.as_ref().unwrap().label);
        assert_eq!(after.parameter.as_ref().unwrap().parameter.as_ref().unwrap().text, before.parameter.as_ref().unwrap().parameter.as_ref().unwrap().text);
        assert_ne!(after.error, before.error);
        assert_eq!(session.command_search.epoch, epoch);
        assert_eq!(session.command_search.recent, ["command.fit_canvas"]);
    }
}
