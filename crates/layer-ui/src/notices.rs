//! Transient notices: refusals and hints raised by canvas gestures. The core
//! authors the text and keeps any action; hosts show each new id once, hide it
//! after a short timeout or at the next canvas contact, and answer with
//! `UiAction::Notice`.
use super::*;
use layer_core::{DrawingRefusal, RetouchSource};
use layer_engine::StrokeRefusal;
use serde::Serialize;

pub fn refusal_message(error: &str) -> Option<MessageId> {
    if let Some(id) = crate::import_report::psd_import_error_message_id(error) {
        return Some(id);
    }
    match error {
        layer_core::MEMORY_BUDGET_EXCEEDED => Some(MessageId::DOCUMENTS_REFUSAL_ADMISSION_BUDGET),
        crate::DRAWING_MEMORY_EXCEEDED => Some(MessageId::DOCUMENTS_TOO_LARGE_MEMORY),
        layer_core::package::storage_budget::STORAGE_UNAVAILABLE => Some(MessageId::DOCUMENTS_REFUSAL_DISK_SPACE),
        layer_core::SAVE_CAPACITY_EXCEEDED => Some(MessageId::DOCUMENTS_REFUSAL_SAVE_CAPACITY),
        layer_core::authored::vector::OUTSIDE_CLIP => Some(MessageId::BALLOON_OUTSIDE_PANEL),
        _ => None,
    }
}

pub const NOTICE_TIMEOUT_NS: u64 = 4_000_000_000;
pub const NOTICE_WITH_ACTIONS_TIMEOUT_NS: u64 = 10_000_000_000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Notice {
    /// Increases with every notice, so a repeated refusal is shown again.
    pub id: u64,
    /// The bubble's accessible name.
    pub name: String,
    pub text: String,
    pub actions: Vec<NoticeAction>,
}

impl Notice {
    pub fn timeout_ns(&self) -> u64 {
        if self.actions.is_empty() { NOTICE_TIMEOUT_NS } else { NOTICE_WITH_ACTIONS_TIMEOUT_NS }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeActionId { CloneSource, UseReference, Flatten, AddMask, EditMask, NewPaintLayer, NewPaintLayerBelow, RasterizeLayer, UseVectorPen, ResetSetting, Merge, Undo, ShowBrushes, ShowLayers, ExportPsd, Cancel }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NoticeAction {
    pub id: NoticeActionId,
    pub label: String,
    pub enabled: bool,
    /// The core's suggested way forward, the notice's first action.
    pub accent: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Copy)]
enum BarRestorePath {
    View,
    MainMenuView,
    OverflowView { zone: crate::HeaderZone, labels: bool },
    CommandSearch,
}

#[derive(Clone)]
enum NoticeCopy {
    Drawing(DrawingRefusal), Stroke(StrokeRefusal), Message(MessageId), Reference { message: MessageId, name: std::sync::Arc<str> },
    LayerLock { kind: layer_core::LayerLock, name: std::sync::Arc<str> },
    Object { layer: OccurrenceHandle, name: std::sync::Arc<str> }, Flatten { hidden: usize, names: Vec<std::sync::Arc<str>> },
    Vector { layer: OccurrenceHandle, name: std::sync::Arc<str>, reason: VectorRefusal },
    Rasterizing { label: MessageId, names: Vec<std::sync::Arc<str>> },
    BrushTypeDropped { label: MessageId, dropped: Vec<std::sync::Arc<str>> },
    PsdImportedClean { name: String },
    PsdFirstSaved { location: String },
    Discarded { name: String, count: usize },
    CanvasBarHidden { path: BarRestorePath },
    QuickMenuRemoved { message: MessageId, name: String },
}

#[derive(Clone)]
enum VectorRefusal { Brush { brush: u32, pen: Option<u32> }, Setting { id: &'static str, label: MessageId, pen: u32 }, Tool { below: bool, tool: Option<CommandId> } }

impl NoticeCopy {
    fn text(&self, localization: &Localizer, tools: &ToolMemory) -> String {
        match self {
            Self::Drawing(reason) => drawing_refusal_text(*reason, localization),
            Self::Stroke(reason) => stroke_refusal_text(*reason, localization),
            Self::Message(message) | Self::Reference { message, .. } => localization.text(*message),
            Self::LayerLock { kind, name } => return lock_name_text(*kind, name, localization),
            Self::Object { name, .. } => {
                let mut args = FluentArgs::new(); args.set("layer", name.as_ref());
                return localization.format(MessageId::OBJECTS_REFUSAL_PAINT, &args);
            }
            Self::Vector { name, reason, .. } => {
                let mut args = FluentArgs::new(); args.set("layer", name.as_ref());
                let message = match reason {
                    VectorRefusal::Brush { brush, .. } => {
                        args.set("brush", tools.label(*brush, localization).unwrap_or_default().to_string());
                        MessageId::OBJECTS_VECTOR_REFUSAL_BRUSH
                    }
                    VectorRefusal::Setting { label, pen, .. } => {
                        args.set("setting", localization.text(*label).to_string());
                        args.set("brush", tools.label(*pen, localization).unwrap_or_default().to_string());
                        MessageId::OBJECTS_VECTOR_REFUSAL_SETTING
                    }
                    VectorRefusal::Tool { tool: Some(tool), .. } => {
                        args.set("tool", tool.localized_label(localization).to_string());
                        MessageId::OBJECTS_VECTOR_REFUSAL_TOOL
                    }
                    VectorRefusal::Tool { tool: None, .. } => MessageId::OBJECTS_VECTOR_REFUSAL_LAYER,
                };
                return localization.format(message, &args);
            }
            Self::Flatten { hidden, names } => {
                let mut args = FluentArgs::new(); args.set("count", *hidden);
                if names.is_empty() { return localization.format(MessageId::COMMANDS_FLATTEN_DISCARDS_HIDDEN_LAYERS, &args); }
                args.set("layers", names.iter().map(|name| name.as_ref()).collect::<Vec<_>>().join(", "));
                return localization.format(MessageId::OBJECTS_FLATTEN_DISCARDS_HIDDEN_LAYERS_AND_PATHS, &args);
            }
            Self::Rasterizing { names, .. } => {
                let mut args = FluentArgs::new();
                args.set("layers", names.iter().map(|name| name.as_ref()).collect::<Vec<_>>().join(", "));
                args.set("count", names.len());
                return localization.format(MessageId::OBJECTS_MERGE_TURNS_PATHS_INTO_PIXELS, &args);
            }
            Self::BrushTypeDropped { label, dropped } => {
                let mut args = FluentArgs::new();
                args.set("type", localization.text(*label).to_string());
                args.set("dropped", dropped.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", "));
                return localization.format(MessageId::BRUSH_SETTINGS_TYPE_DROPPED, &args);
            }
            Self::QuickMenuRemoved { message, name } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                return localization.format(*message, &args);
            }
            Self::PsdImportedClean { name } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                return localization.format(MessageId::DOCUMENTS_IMPORT_REPORT_CLEAN_NOTICE, &args);
            }
            Self::PsdFirstSaved { location } => {
                let mut args = FluentArgs::new();
                args.set("location", location.as_str());
                return localization.format(MessageId::DOCUMENTS_PSD_FIRST_SAVE_NOTICE, &args);
            }
            Self::Discarded { name, count } => {
                let mut args = FluentArgs::new();
                args.set("name", name.as_str());
                args.set("count", *count);
                return localization.format(if *count == 1 { MessageId::DOCUMENTS_DISCARDED } else { MessageId::DOCUMENTS_DISCARDED_COUNT }, &args);
            }
            Self::CanvasBarHidden { path } => {
                let bar_name = localization.text(MessageId::WORKSPACE_BAR_CANVAS_ACTION);
                let view = localization.text(MessageId::MENU_VIEW);
                let join = |parent: &str, child: &str| {
                    let mut p = FluentArgs::new();
                    p.set("path", parent);
                    p.set("label", child);
                    localization.format(MessageId::COMMANDS_PATH, &p)
                };
                let menu_path = match path {
                    BarRestorePath::View => view.to_string(),
                    BarRestorePath::MainMenuView => join(localization.text(MessageId::MENU_MAIN_MENU).as_ref(), view.as_ref()),
                    BarRestorePath::OverflowView { zone, labels } => {
                        let menu_label = if *labels {
                            HeaderItem::MenuLabels.localized_label(localization)
                        } else {
                            HeaderItem::Menu.localized_label(localization)
                        };
                        join(zone.overflow_label(localization).as_ref(), &join(&menu_label, view.as_ref()))
                    }
                    BarRestorePath::CommandSearch => {
                        localization.text(MessageId::COMMAND_SEARCH_COMMANDS).trim_end_matches('…').to_string()
                    }
                };
                let mut args = FluentArgs::new();
                args.set("bar", bar_name.to_string());
                args.set("path", menu_path);
                return localization.format(MessageId::WORKSPACE_BAR_HIDDEN_NOTICE, &args);
            }
        }.to_string()
    }
    fn action_label(&self, id: NoticeActionId, localization: &Localizer, tools: &ToolMemory) -> String {
        match (self, id) {
            (Self::Reference { name, .. }, _) => {
                let mut args = FluentArgs::new(); args.set("name", name.as_ref());
                localization.format(MessageId::RESOURCES_REFERENCE_USE_LAYER, &args)
            }
            (_, NoticeActionId::CloneSource) => CommandId::CloneSourceArm.localized_label(localization).to_string(),
            (_, NoticeActionId::UseReference) => CommandId::UseReferenceBelow.localized_label(localization).to_string(),
            (_, NoticeActionId::Flatten) => CommandId::FlattenImage.localized_label(localization).to_string(),
            (Self::Rasterizing { label, .. }, NoticeActionId::Merge) => localization.text(*label).to_string(),
            (_, NoticeActionId::Merge) => String::new(),
            (_, NoticeActionId::AddMask) => localization.text(MessageId::OBJECTS_ACTION_ADD_MASK).to_string(),
            (_, NoticeActionId::EditMask) => localization.text(MessageId::OBJECTS_ACTION_EDIT_MASK).to_string(),
            (_, NoticeActionId::NewPaintLayer) => localization.text(MessageId::OBJECTS_ACTION_NEW_PAINT_LAYER).to_string(),
            (_, NoticeActionId::NewPaintLayerBelow) => localization.text(MessageId::OBJECTS_ACTION_NEW_PAINT_LAYER_BELOW).to_string(),
            (_, NoticeActionId::RasterizeLayer) => CommandId::RasterizeLayer.localized_label(localization).to_string(),
            (Self::Vector { reason: VectorRefusal::Setting { label, .. }, .. }, NoticeActionId::ResetSetting) => {
                let mut args = FluentArgs::new(); args.set("setting", localization.text(*label).to_string());
                localization.format(MessageId::OBJECTS_ACTION_RESET_SETTING, &args)
            }
            (Self::Vector { reason: VectorRefusal::Brush { pen: Some(pen), .. }, .. }, NoticeActionId::UseVectorPen) => {
                let mut args = FluentArgs::new(); args.set("brush", tools.label(*pen, localization).unwrap_or_default().to_string());
                localization.format(MessageId::OBJECTS_ACTION_USE_BRUSH, &args)
            }
            (_, NoticeActionId::UseVectorPen | NoticeActionId::ResetSetting) => String::new(),
            (_, NoticeActionId::Undo) => CommandId::Undo.localized_label(localization).to_string(),
            (_, NoticeActionId::ShowBrushes) => localization.text(MessageId::WORKSPACE_ACTION_SHOW).to_string(),
            (_, NoticeActionId::ShowLayers) => Panel::Layers.localized_label(localization).to_string(),
            (_, NoticeActionId::ExportPsd) => localization.text(MessageId::DOCUMENTS_EXPORT_PSD_ACTION).to_string(),
            (_, NoticeActionId::Cancel) => localization.text(MessageId::COMMON_CANCEL).to_string(),
        }
    }
}

#[derive(Clone)]
pub(super) enum NoticeRun {
    Dispatch(Box<UiAction>),
    RevealMask(OccurrenceHandle),
    RevealPanel(Panel),
    Bake(layer_core::MergeKind),
    PaintLayerUnder,
    UndoBrushWindow(u64),
    UndoWorkspace { workspace: Option<String>, generation: Option<u64> },
    UndoQuickMenu(Box<QuickMenuUndo>),
    ExportPsd(String),
}

#[derive(Default)]
pub(super) struct Notices {
    last_id: u64,
    copy: Option<NoticeCopy>,
    actions: Vec<(NoticeActionId, NoticeRun)>,
    owner: u64,
    epoch: u64,
    window: bool,
    changed: bool,
    held: Option<Notice>,
    /// The mask whose editing session already explained dry coverage.
    dry_mask: Option<SourceTarget>,
    filter_limits: [u64; 2],
}

impl Notices {
    pub(super) fn publishing(&self) -> bool {
        self.changed
    }
    pub(super) fn filter_limits_reached(&mut self, counts: [u64; 2]) -> [bool; 2] {
        let seen = std::mem::replace(&mut self.filter_limits, counts);
        [seen[0] < counts[0], seen[1] < counts[1]]
    }
}

pub(super) fn locked_layer_message(doc: &layer_core::Document) -> MessageId {
    if doc.working.occurrence.is_some_and(|h| doc.is_locked(h)) {
        MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED
    } else {
        MessageId::COMMANDS_A_SELECTED_LAYER_IS_LOCKED
    }
}

fn lock_name_text(kind: layer_core::LayerLock, name: &str, l: &Localizer) -> String {
    let mut args = FluentArgs::new();
    args.set("layer", name);
    l.format(
        if kind == layer_core::LayerLock::Position {
            MessageId::COMMANDS_LAYER_POSITION_LOCKED
        } else {
            MessageId::COMMANDS_LAYER_PIXELS_LOCKED
        },
        &args,
    )
}

pub(super) fn lock_holder_text(
    doc: &layer_core::Document,
    lock: layer_core::LayerLock,
    holder: OccurrenceHandle,
    editing_fallback: MessageId,
    l: &Localizer,
) -> std::sync::Arc<str> {
    if lock == layer_core::LayerLock::Editing {
        return l.text(editing_fallback);
    }
    let name = doc.scene().occurrence(holder).map_or("", |o| o.name.as_ref());
    lock_name_text(lock, name, l).into()
}

pub(super) fn protected_position_text(
    doc: &layer_core::Document,
    target: OccurrenceHandle,
    l: &Localizer,
) -> std::sync::Arc<str> {
    let fallback = if Some(target) == doc.working.occurrence {
        MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED
    } else {
        MessageId::COMMANDS_A_SELECTED_LAYER_IS_LOCKED
    };
    match doc.position_lock_holder(target) {
        Some((lock, holder)) => lock_holder_text(doc, lock, holder, fallback, l),
        None => l.text(fallback),
    }
}

pub(super) fn drawing_refusal_for(
    doc: &layer_core::Document,
    roots: Option<&[OccurrenceHandle]>,
    refusal: DrawingRefusal,
    l: &Localizer,
) -> std::sync::Arc<str> {
    if matches!(refusal, DrawingRefusal::Locked | DrawingRefusal::BaseLocked) {
        let holder = match roots {
            Some(roots) => doc.first_lock_holder(roots, layer_core::Document::pixels_lock_holder),
            None => doc.drawing_lock_holder(),
        };
        if let Some((lock @ (layer_core::LayerLock::Position | layer_core::LayerLock::Pixels), id)) = holder {
            return lock_holder_text(doc, lock, id, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED, l);
        }
    }
    drawing_refusal_text(refusal, l)
}

pub(super) fn drawing_refusal_text(refusal: DrawingRefusal, l: &Localizer) -> std::sync::Arc<str> {
    match refusal {
        DrawingRefusal::NoLayer => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_SELECT_A_LAYER_TO_DRAW_ON),
        DrawingRefusal::Locked => l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED),
        DrawingRefusal::BaseLocked => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THE_LAYER_BELOW_THIS_EFFECT_IS_LOCKED),
        DrawingRefusal::Group => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_A_GROUP_HAS_NO_PIXELS_OF_ITS_OWN_SELECT_A_LAYER_INSIDE_IT),
        DrawingRefusal::Fill => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_ADD_A_MASK_TO_PAINT_ON_THIS_FILL_LAYER),
        DrawingRefusal::SelectionLayer => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_A_SELECTION_LAYER_HOLDS_A_SELECTION_NOT_PAINT),
        DrawingRefusal::EffectWithoutBase => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THIS_EFFECT_LAYER_HAS_NO_LAYER_BELOW_IT_TO_DRAW_ON),
        DrawingRefusal::Mask => l.text(MessageId::COMMANDS_RETURN_TO_THE_LAYER_S_ARTWORK_FIRST),
        DrawingRefusal::EffectMask => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THIS_TOOL_DRAWS_ON_ARTWORK_NOT_ON_AN_EFFECT_LAYER_S_MASK),
        DrawingRefusal::Object => l.text(MessageId::OBJECTS_REFUSAL_LAYER),
        DrawingRefusal::Vector => l.text(MessageId::OBJECTS_VECTOR_REFUSAL_LAYER),
    }
}

fn stroke_refusal_text(refusal: StrokeRefusal, l: &Localizer) -> std::sync::Arc<str> {
    match refusal {
        StrokeRefusal::Target(refusal) => drawing_refusal_text(refusal, l),
        StrokeRefusal::AlphaLocked => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_ALPHA_LOCK_KEEPS_THIS_LAYER_S_TRANSPARENCY_SO_ERASING_HAS_NO_EFFECT),
        StrokeRefusal::DryMask => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_MASKS_TAKE_DRY_COVERAGE_SO_THIS_BRUSH_PAINTS_WITHOUT_ITS_WET_OR_BLENDING_BEHAVIOR),
        StrokeRefusal::EmptySource(RetouchSource::Editing) => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THIS_LAYER_IS_EMPTY_SO_THERE_S_NOTHING_TO_COPY),
        StrokeRefusal::EmptySource(RetouchSource::References) => {
            l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THIS_LAYER_IS_EMPTY_AND_THERE_S_NO_LAYER_BELOW_IT_TO_COPY_FROM)
        }
        StrokeRefusal::NoCloneSource => l.text(MessageId::COMMANDS_REFUSAL_NOTICES_CHOOSE_WHERE_TO_COPY_FROM_FIRST),
    }
}

fn shown(actions: Vec<(NoticeAction, NoticeRun)>) -> Vec<NoticeAction> {
    actions.into_iter().enumerate().map(|(index, (action, _))| NoticeAction { accent: index == 0, ..action }).collect()
}

pub(super) const NO_REFERENCE_BELOW: MessageId = MessageId::COMMANDS_REFUSAL_NOTICES_NO_VISIBLE_PHOTO_OR_PAINT_LAYER_BELOW;

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn refresh_notice_localization(&mut self) {
        if let Some(notice) = self.state.notice.as_mut().or(self.notices.held.as_mut()) {
            notice.name = self.state.localization.text(MessageId::OBJECTS_NOTICE_NAME).to_string();
            self.notices.changed = true;
        }
        if let (Some(copy), Some(notice)) = (self.notices.copy.clone(), self.state.notice.as_mut().or(self.notices.held.as_mut())) {
            notice.text = copy.text(&self.state.localization, &self.tools);
            for action in &mut notice.actions { action.label = copy.action_label(action.id, &self.state.localization, &self.tools); }
            self.notices.changed = true;
        }
        if let Some(copy @ (NoticeCopy::Object { .. } | NoticeCopy::Vector { .. })) = self.notices.copy.clone() {
            let actions = self.object_refusal_actions(&copy);
            if let Some(notice) = self.state.notice.as_mut().or(self.notices.held.as_mut()) { notice.actions = shown(actions); }
        }
    }

    pub fn update_notice_text(&mut self, id: u64, text: String) -> bool {
        let Some(notice) = self.state.notice.as_mut().or(self.notices.held.as_mut()).filter(|notice| notice.id == id) else { return false; };
        if notice.text != text {
            notice.text = text;
            self.notices.changed = true;
        }
        true
    }

    pub fn notify(&mut self, text: impl Into<String>) {
        let text=text.into();
        if let Some(message)=refusal_message(&text) {self.raise_message_notice(message);}
        else { self.raise_notice(text, Vec::new()); }
    }
    pub fn notify_window(&mut self, text: impl Into<String>) {
        self.notify(text);
        self.notices.window = true;
    }
    pub fn publish_window_notice(&mut self, text: impl Into<String>) -> UiChange {
        self.notify_window(text);
        self.changed(regions::HOST, false)
    }

    pub fn raise_message_notice(&mut self, message: MessageId) {
        self.raise_notice(self.localization().text(message).to_string(), Vec::new());
        self.notices.copy = Some(NoticeCopy::Message(message));
    }
    #[cfg(test)]
    pub(super) fn notice_message(&self) -> Option<MessageId> {
        match self.notices.copy {
            Some(NoticeCopy::Message(message)) => Some(message),
            _ => None,
        }
    }

    pub(super) fn notify_flats_added(&mut self) {
        if self.panel_visible(Panel::Layers) { return; }
        let copy = NoticeCopy::Message(MessageId::DOCUMENTS_FLATS_ADDED);
        let layers = self.notice_choice(&copy, NoticeActionId::ShowLayers, NoticeRun::RevealPanel(Panel::Layers), None);
        self.raise_notice(copy.text(self.localization(), &self.tools), vec![layers]);
        self.notices.copy = Some(copy);
    }

    pub fn raise_psd_imported_clean_notice(&mut self, name: String) {
        let copy = NoticeCopy::PsdImportedClean { name };
        let text = copy.text(self.localization(), &self.tools);
        self.raise_notice(text, Vec::new());
        self.notices.copy = Some(copy);
    }

    pub fn raise_psd_first_save_notice(&mut self, location: String, suggested_name: String) {
        let copy = NoticeCopy::PsdFirstSaved { location };
        let text = copy.text(self.localization(), &self.tools);
        let export = self.notice_choice(&copy, NoticeActionId::ExportPsd, NoticeRun::ExportPsd(suggested_name), None);
        self.raise_notice(text, vec![export]);
        self.notices.copy = Some(copy);
    }

    pub fn raise_discarded_notice(&mut self, discarded: Vec<(String, crate::gallery::GalleryRef)>) {
        let Some((name, _)) = discarded.first() else { return };
        let copy = NoticeCopy::Discarded { name: name.clone(), count: discarded.len() };
        let text = copy.text(self.localization(), &self.tools);
        let restore = UiAction::Gallery { action: crate::gallery::GalleryAction::Restore { targets: discarded.into_iter().map(|(_, copy)| copy).collect() } };
        let undo = self.notice_choice(&copy, NoticeActionId::Undo, NoticeRun::Dispatch(Box::new(restore)), None);
        self.raise_notice(text, vec![undo]);
        self.notices.copy = Some(copy);
        self.notices.window = true;
    }

    pub fn raise_request_failure(&mut self, error: String) {
        match refusal_message(&error) {
            Some(message) => self.raise_message_notice(message),
            None => self.raise_notice(error, Vec::new()),
        }
    }

    pub fn last_notice_id(&self) -> u64 {
        self.notices.last_id
    }

    pub(super) fn filter_limit_counts(&self) -> [u64; 2] {
        let backend = self.engine.backend();
        [backend.skipped_filter_previews(), backend.refused_filter_bakes()]
    }

    pub(super) fn raise_notice(&mut self, text: String, actions: Vec<(NoticeAction, NoticeRun)>) {
        let notices = &mut self.notices;
        notices.last_id += 1;
        notices.epoch = self.state.document_file.epoch;
        notices.owner = self.engine.document().owner;
        notices.window = false;
        notices.changed = true;
        notices.actions = actions.iter().map(|(action, run)| (action.id, run.clone())).collect();
        notices.copy = None;
        let name = self.state.localization.text(MessageId::OBJECTS_NOTICE_NAME).to_string();
        let notice = Some(Notice { id: notices.last_id, name, text, actions: shown(actions) });
        (self.state.notice, self.notices.held) = if self.launch_covering() { (None, notice) } else { (notice, None) };
    }

    pub(super) fn release_held_notice(&mut self) {
        if self.notices.held.is_some() && !self.launch_covering() {
            self.state.notice = self.notices.held.take();
            self.notices.changed = true;
        }
    }

    fn notice_choice(&self, copy: &NoticeCopy, id: NoticeActionId, run: NoticeRun, reason: Option<std::sync::Arc<str>>) -> (NoticeAction, NoticeRun) {
        (NoticeAction { id, label: copy.action_label(id, self.localization(), &self.tools), enabled: reason.is_none(), accent: false, reason: reason.map(|r| r.to_string()) }, run)
    }

    fn object_refusal_actions(&self, copy: &NoticeCopy) -> Vec<(NoticeAction, NoticeRun)> {
        let (NoticeCopy::Object { layer, .. } | NoticeCopy::Vector { layer, .. }) = *copy else { return Vec::new(); };
        let doc = self.engine.document();
        let Some(occurrence) = doc.scene().occurrence(layer) else { return Vec::new(); };
        let l = self.localization();
        let locked = doc.is_locked(layer).then(|| l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED));
        let parent_locked = doc.scene().parent(layer).filter(|parent| doc.is_locked(*parent)).map(|_| l.text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED));
        let id = occurrence_token(layer);
        let rasterize = self.command(CommandId::RasterizeLayer);
        let dispatch = |action: UiAction| NoticeRun::Dispatch(Box::new(action));
        let new_layer = |run: NoticeRun, id| self.notice_choice(copy, id, run, parent_locked.clone());
        let first = match copy {
            NoticeCopy::Vector { reason: VectorRefusal::Brush { pen: Some(pen), .. }, .. } => Some(self.notice_choice(copy, NoticeActionId::UseVectorPen, dispatch(UiAction::SelectBrush { id: *pen }), None)),
            NoticeCopy::Vector { reason: VectorRefusal::Setting { id, .. }, .. } => Some(self.notice_choice(copy, NoticeActionId::ResetSetting, dispatch(UiAction::ResetToolSetting { id: (*id).into() }), None)),
            NoticeCopy::Vector { .. } => None,
            _ => Some(match &occurrence.mask {
                Some(_) => self.notice_choice(copy, NoticeActionId::EditMask, dispatch(UiAction::Layer { action: LayerAction::Select { id, mask: true } }), locked),
                None => self.notice_choice(copy, NoticeActionId::AddMask, NoticeRun::RevealMask(layer), locked),
            }),
        };
        let paint = match copy {
            NoticeCopy::Vector { reason: VectorRefusal::Tool { below: true, .. }, .. } => new_layer(NoticeRun::PaintLayerUnder, NoticeActionId::NewPaintLayerBelow),
            _ => new_layer(dispatch(UiAction::Layer { action: LayerAction::New { group: false, clipped: false } }), NoticeActionId::NewPaintLayer),
        };
        first.into_iter().chain([paint, self.notice_choice(copy, NoticeActionId::RasterizeLayer, dispatch(UiAction::Invoke { command: CommandId::RasterizeLayer }),
            (!rasterize.enabled).then(|| rasterize.disabled_reason.clone().unwrap_or_default()))]).collect()
    }

    pub(super) fn notify_object_refusal(&mut self, layer: OccurrenceHandle, brush: bool) {
        let doc = self.engine.document();
        let Some(name) = doc.scene().occurrence(layer).map(|o| o.name.clone()) else { return; };
        let copy = if doc.scene().vector_layer(layer).is_none() { NoticeCopy::Object { layer, name } } else {
            let below = matches!(self.layer_interaction.tool, LayerCanvasTool::Gradient { .. } | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::PaintUnfilled {..} | LayerCanvasTool::LassoFill | LayerCanvasTool::Region { fill: true, .. });
            NoticeCopy::Vector { layer, name, reason: if brush { self.vector_brush_refusal() } else { VectorRefusal::Tool { below, tool: ToolVariant::active(&self.state).map(ToolVariant::command) } } }
        };
        let actions = self.object_refusal_actions(&copy);
        self.raise_notice(copy.text(self.localization(), &self.tools), actions);
        self.notices.copy = Some(copy);
    }

    pub(super) fn explain_chosen_tool(&mut self) {
        self.forget_brush_restore();
        let doc = self.engine.document();
        let Some(layer) = doc.working.occurrence.filter(|layer| self.object_content() && !doc.is_locked(*layer)) else { return; };
        let tool = self.layer_interaction.tool;
        let brush = tool == LayerCanvasTool::Paint;
        let refused = if brush {
            !self.vector_brush_accepts(self.state.brush.tool == Tool::Eraser || self.state.colors.transparent())
        } else {
            tool.draws() && !(self.editing_vector_layer().is_some()
                && matches!(tool, LayerCanvasTool::Figure { .. } | LayerCanvasTool::LassoFill | LayerCanvasTool::Region { fill: true, .. } | LayerCanvasTool::EncloseFill { .. } | LayerCanvasTool::PaintUnfilled { .. }))
        };
        if refused {
            self.notify_object_refusal(layer, brush);
        } else if matches!(self.notices.copy, Some(NoticeCopy::Object { .. } | NoticeCopy::Vector { .. })) {
            self.dismiss_notice();
        }
    }

    fn vector_brush_refusal(&self) -> VectorRefusal {
        let preset = self.state.brush.preset;
        let prepared = self.prepared_tools_for(preset);
        let blocker = prepared.path_blocker(preset)
            .and_then(|id| self.state.tool_settings.iter().find(|setting| setting.id == id));
        match blocker {
            Some(setting) => VectorRefusal::Setting { id: setting.id, label: setting.label_id, pen: preset },
            None => VectorRefusal::Brush { brush: preset, pen: self.vector_pen() },
        }
    }

    fn reveal_layer_mask(&mut self, layer: OccurrenceHandle) -> Result<(), String> {
        let doc = self.engine.document();
        let occurrence = doc.scene().occurrence(layer).ok_or("Unknown layer")?.clone();
        if occurrence.mask.is_some() { return self.layer_action(LayerAction::Select { id: occurrence_token(layer), mask: true }); }
        if doc.is_locked(layer) { return Err(self.localization().text(MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED).to_string()); }
        let handle = doc.artwork.coverage.next_handle();
        let snapshot = layer_core::CoverageSnapshot::reveal_all(handle, doc.composition().size, [0; 2]);
        let coverage = layer_core::RecordChange::insert(&doc.artwork.coverage, snapshot.source);
        let mut owner = occurrence;
        owner.mask = Some(layer_core::authored::MaskUse { source: coverage.handle, ..snapshot.use_ });
        let mut working = doc.working.clone();
        working.occurrence = Some(layer);
        working.target = Some(SourceTarget::Coverage(coverage.handle));
        working.inspect_mask = None;
        let edit = layer_core::Edit::Batch(vec![layer_core::Edit::Coverage(coverage),
            layer_core::Edit::Occurrence(layer_core::RecordChange::replace(&doc.artwork.occurrences, layer, Some(owner))?), layer_core::Edit::Working(working)]);
        self.defer_retire_controls_str(control_offers::RetireEnd::Finish, Self::holds_tool)?;
        self.layer_edit(edit)?;
        self.layer_interaction.tool = LayerCanvasTool::Paint;
        self.state.layer_tools.tool = LayerCanvasTool::Paint;
        self.refresh_tools();
        Ok(())
    }

    pub(super) fn notify_brush_step(&mut self, text: String, show: Option<crate::BrushLibraryAction>, undo: Option<u64>) {
        let l = self.localization();
        let show = show.map(|action| (NoticeActionId::ShowBrushes, l.text(MessageId::WORKSPACE_ACTION_SHOW), NoticeRun::Dispatch(Box::new(UiAction::BrushLibrary { action }))));
        let undo = undo.map(|step| (NoticeActionId::Undo, CommandId::Undo.localized_label(l), NoticeRun::UndoBrushWindow(step)));
        let actions = show.into_iter().chain(undo).enumerate().map(|(index, (id, label, run))| {
            (NoticeAction { id, label: label.to_string(), enabled: true, accent: index == 0, reason: None }, run)
        }).collect();
        self.raise_notice(text, actions);
        self.notices.window = true;
    }

    pub(super) fn retire_brush_notice_unless(&mut self, latest_step_id: u64) {
        let stale = self.notices.actions.iter().any(|(_, run)| {
            matches!(run, NoticeRun::UndoBrushWindow(step) if *step != latest_step_id)
        });
        if stale {
            self.notices.actions.retain(|(_, run)| {
                !matches!(run, NoticeRun::UndoBrushWindow(_))
            });
            for notice in [self.state.notice.as_mut(), self.notices.held.as_mut()].into_iter().flatten() {
                notice.actions.retain(|action| action.id != NoticeActionId::Undo);
            }
            self.notices.changed = true;
        }
    }

    pub(super) fn notify_brush_type_dropped(&mut self, label: MessageId, dropped: Vec<std::sync::Arc<str>>) {
        let copy = NoticeCopy::BrushTypeDropped { label, dropped };
        self.raise_notice(copy.text(self.localization(), &self.tools), Vec::new());
        self.notices.copy = Some(copy);
    }

    pub(super) fn notify_quick_menu_removed(&mut self, message: MessageId, name: String, undo: QuickMenuUndo) {
        let copy = NoticeCopy::QuickMenuRemoved { message, name };
        let text = copy.text(self.localization(), &self.tools);
        let undo = self.notice_choice(&copy, NoticeActionId::Undo, NoticeRun::UndoQuickMenu(Box::new(undo)), None);
        self.raise_notice(text, vec![undo]);
        self.notices.copy = Some(copy);
        self.notices.window = true;
    }

    pub(super) fn retire_quick_menu_notice(&mut self) {
        let stale = self.notices.actions.iter().any(|(_, run)| matches!(run, NoticeRun::UndoQuickMenu(_)));
        if stale {
            self.notices.actions.retain(|(_, run)| !matches!(run, NoticeRun::UndoQuickMenu(_)));
            for notice in [self.state.notice.as_mut(), self.notices.held.as_mut()].into_iter().flatten() {
                notice.actions.retain(|action| action.id != NoticeActionId::Undo);
            }
            self.notices.changed = true;
        }
    }

    pub(super) fn retire_workspace_notice(&mut self) {
        let current_workspace = self.managed_workspace.as_ref().map(|w| w.id.as_str());
        let current_generation = self.workspace_history.generation();
        let stale = self.notices.actions.iter().any(|(_, run)| {
            matches!(run, NoticeRun::UndoWorkspace { workspace, generation } if workspace.as_deref() != current_workspace || *generation != current_generation)
        });
        if stale {
            self.notices.actions.retain(|(_, run)| !matches!(run, NoticeRun::UndoWorkspace { .. }));
            for notice in [self.state.notice.as_mut(), self.notices.held.as_mut()].into_iter().flatten() {
                notice.actions.retain(|action| action.id != NoticeActionId::Undo);
            }
            self.notices.changed = true;
        }
    }

    pub(super) fn notify_canvas_bar_hidden(&mut self) {
        let path = if self.state.platform == Platform::Mac {
            BarRestorePath::View
        } else if self.phone_layout().is_some() {
            BarRestorePath::MainMenuView
        } else {
            let menu = self.state.workspace.layout.header_presentation.menu.unwrap_or_else(|| {
                let projected = self.state.workspace.layout.header.projected_for_host(self.state.platform, self.state.gallery_available);
                if projected.entries().any(|e| e.item == HeaderItem::MenuLabels) {
                    crate::HeaderMenuPresentation::MenuBar
                } else if projected.entries().any(|e| e.item == HeaderItem::Menu) || projected.needs_recovery(false) {
                    crate::HeaderMenuPresentation::MainMenu
                } else {
                    crate::HeaderMenuPresentation::None
                }
            });
            match menu {
                crate::HeaderMenuPresentation::MenuBar => BarRestorePath::View,
                crate::HeaderMenuPresentation::MainMenu => BarRestorePath::MainMenuView,
                crate::HeaderMenuPresentation::Overflow { zone, labels } => BarRestorePath::OverflowView { zone, labels },
                crate::HeaderMenuPresentation::None => BarRestorePath::CommandSearch,
            }
        };
        let copy = NoticeCopy::CanvasBarHidden { path };
        let text = copy.text(self.localization(), &self.tools);
        let undo = self.notice_choice(
            &copy,
            NoticeActionId::Undo,
            NoticeRun::UndoWorkspace {
                workspace: self.managed_workspace.as_ref().map(|w| w.id.clone()),
                generation: self.workspace_history.generation(),
            },
            None,
        );
        self.raise_notice(text, vec![undo]);
        self.notices.copy = Some(copy);
    }

    pub(super) fn dismiss_other_brush_refusal(&mut self, brush: u32) {
        if matches!(&self.notices.copy, Some(NoticeCopy::Vector { reason: VectorRefusal::Setting { pen, .. }, .. }) if *pen != brush) { self.dismiss_notice(); }
    }

    pub(super) fn dismiss_notice(&mut self) {
        if self.state.notice.take().is_some() | self.notices.held.take().is_some() {
            self.notices.window = false;
            self.notices.actions.clear();
            self.notices.copy = None;
            self.notices.changed = true;
        }
    }

    /// Identifies the current notice so a contact can clear it unless the
    /// contact raised a new one.
    pub(super) fn notice_id(&self) -> Option<u64> {
        self.state.notice.as_ref().map(|n| n.id)
    }

    pub(super) fn dismiss_notice_unless_raised(&mut self, before: Option<u64>) {
        if before.is_some() && self.notice_id() == before {
            self.dismiss_notice();
        }
    }

    pub(super) fn notice_regions(&mut self) -> u32 {
        self.release_held_notice();
        self.retire_workspace_notice();
        if !self.notices.window && self.notices.epoch != self.state.document_file.epoch {
            self.dismiss_notice();
            self.notices.epoch = self.state.document_file.epoch;
        }
        if std::mem::take(&mut self.notices.changed) { regions::HOST } else { 0 }
    }

    /// Keep notice ids increasing across the documents of one window.
    pub(super) fn inherit_notice_ids(&mut self, previous: &Self) {
        self.notices.last_id = self.notices.last_id.max(previous.notices.last_id);
        if previous.notices.window || self.notices.window {
            self.state.notice = previous.notices.window.then(||previous.state.notice.clone()).flatten();
            self.notices.held = previous.notices.window.then(||previous.notices.held.clone()).flatten();
            self.notices.copy = previous.notices.window.then(||previous.notices.copy.clone()).flatten();
            self.notices.actions = if previous.notices.window { previous.notices.actions.clone() } else { Vec::new() };
            self.notices.window = previous.notices.window;
            self.notices.changed = true;
        }
    }

    pub(super) fn notice_action(&mut self, id: u64, accept: bool, action: Option<NoticeActionId>) -> GateResult<UiChange> {
        if self.notice_id() != Some(id) {
            return Err("This notice was already dismissed".into());
        }
        let enabled = |token: NoticeActionId| self.state.notice.as_ref().is_some_and(|n| n.actions.iter().any(|a| a.id == token && a.enabled));
        let chosen = if !accept { None } else {
            let token = action.or_else(|| self.state.notice.as_ref()?.actions.iter().find(|a| a.enabled).map(|a| a.id));
            if token.is_some_and(|token| !enabled(token)) { return Err("This action isn't available".into()); }
            token.and_then(|token| self.notices.actions.iter().find(|(id, _)| *id == token).map(|(_, run)| run.clone()))
        };
        if matches!(chosen, Some(NoticeRun::UndoBrushWindow(_))) {
            if self.conflicts(control_offers::EditPlaces::BRUSH.union(control_offers::EditPlaces::BRUSH_CURVE)) {
                return Ok(UiChange::default());
            }
            self.check_session_gate()?;
        }
        let copy = self.notices.copy.clone();
        let current = self.notices.owner == self.engine.document().owner && self.notices.epoch == self.state.document_file.epoch;
        self.dismiss_notice();
        let Some(run) = chosen else { return Ok(self.changed(0, false)); };
        if let Some(NoticeCopy::Object { layer, .. } | NoticeCopy::Vector { layer, .. }) = &copy {
            let doc = self.engine.document();
            let kept = match copy { Some(NoticeCopy::Vector { .. }) => doc.scene().vector_layer(*layer).is_some(), _ => doc.scene().object_layer(*layer).is_some() };
            if !current || doc.working.occurrence != Some(*layer) || !kept {
                self.raise_message_notice(MessageId::OBJECTS_NOTICE_STALE);
                return Ok(self.changed(0, false));
            }
        }
        let result: GateResult<UiChange> = match run {
            NoticeRun::Dispatch(action) => self.dispatch(*action).map_err(GateError::Failed),
            NoticeRun::RevealMask(layer) => self.reveal_layer_mask(layer).map(|()| {
                self.refresh_document();
                self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS, true)
            }).map_err(GateError::Failed),
            NoticeRun::RevealPanel(panel) => {
                let hidden = if self.phone_layout().is_some() { self.state.phone.hidden } else { self.state.workspace.zen_mode };
                let shown = if hidden { self.dispatch(UiAction::Invoke { command: CommandId::ZenMode }) } else { Ok(self.changed(0, false)) };
                shown.and_then(|shown| Ok(shown.merged(self.reveal_panel(panel)?))).map_err(GateError::Failed)
            }
            NoticeRun::Bake(kind) => self.bake(kind).map(|_| self.changed(regions::DOCUMENT | regions::COMMANDS, true)).map_err(GateError::Failed),
            NoticeRun::PaintLayerUnder => self.new_paint_layer_under().map(|_| {
                self.refresh_document();
                self.changed(regions::DOCUMENT | regions::BRUSH | regions::COMMANDS, true)
            }).map_err(GateError::Failed),
            NoticeRun::UndoBrushWindow(step_id) => {
                if self.brush_history.latest_step_id() != Some(step_id) {
                    Ok(self.changed(0, false))
                } else {
                    self.apply_brush_window_step(false, None)
                        .map(|extra| self.changed(regions::BRUSH | regions::COMMANDS | regions::HOST | extra, false))
                }
            }
            NoticeRun::UndoWorkspace { workspace, generation } => {
                let current_workspace = self.managed_workspace.as_ref().map(|w| w.id.as_str());
                if current_workspace != workspace.as_deref() || self.workspace_history.generation() != generation {
                    Ok(self.changed(0, false))
                } else {
                    self.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).map_err(GateError::Failed)
                }
            }
            NoticeRun::UndoQuickMenu(undo) => self.undo_quick_menu_removal(*undo).map_err(GateError::Failed),
            NoticeRun::ExportPsd(suggested_name) => self.request_psd_export(suggested_name).map(|()| self.changed(regions::DOCUMENT | regions::HOST, false)).map_err(GateError::Failed),
        };
        match result {
            Ok(change) => Ok(change),
            Err(GateError::Deferred) => Err(GateError::Deferred),
            Err(GateError::Failed(reason)) => {
                self.notify(reason);
                Ok(self.changed(0, false))
            }
        }
    }

    pub(super) fn notify_lock_refusal(&mut self, lock: layer_core::LayerLock, holder: OccurrenceHandle, editing_fallback: MessageId) {
        if lock == layer_core::LayerLock::Editing {
            self.raise_message_notice(editing_fallback);
            return;
        }
        let name = self.engine.document().scene().occurrence(holder).map_or_else(|| "".into(), |o| o.name.clone());
        let copy = NoticeCopy::LayerLock { kind: lock, name };
        self.raise_notice(copy.text(self.localization(), &self.tools), Vec::new());
        self.notices.copy = Some(copy);
    }

    pub(super) fn notify_stroke_refusal_for(&mut self, event: &PenEvent, down: Option<&layer_engine::ContactSettings>) {
        let refusal = down.map_or_else(|| self.engine.stroke_refusal(event), |d| self.engine.stroke_refusal_for(event, d));
        if refusal == Some(StrokeRefusal::DryMask) {
            let mask = self.engine.document().drawing_target();
            if self.notices.dry_mask == mask {
                return;
            }
            self.notices.dry_mask = mask;
        }
        match refusal {
            Some(StrokeRefusal::EmptySource(RetouchSource::References)) if self.reference_below().is_some() => self
                .offer_reference_below(MessageId::RESOURCES_REFERENCE_EMPTY_UNMARKED),
            Some(StrokeRefusal::Target(DrawingRefusal::Object | DrawingRefusal::Vector)) => {
                if let Some(layer) = self.engine.document().working.occurrence { self.notify_object_refusal(layer, true); }
            }
            Some(StrokeRefusal::Target(DrawingRefusal::Locked)) => {
                let doc = self.engine.document();
                let fallback = locked_layer_message(doc);
                if let Some((lock, holder)) = doc.drawing_lock_holder()
                    .or_else(|| doc.first_lock_holder(&doc.selected_roots(), layer_core::Document::pixels_lock_holder))
                {
                    self.notify_lock_refusal(lock, holder, fallback);
                } else {
                    self.raise_message_notice(fallback);
                }
            }
            Some(StrokeRefusal::Target(DrawingRefusal::BaseLocked)) => {
                if let Some((lock, holder)) = self.engine.document().drawing_lock_holder() {
                    self.notify_lock_refusal(lock, holder, MessageId::COMMANDS_REFUSAL_NOTICES_THE_LAYER_BELOW_THIS_EFFECT_IS_LOCKED);
                } else {
                    self.raise_message_notice(MessageId::COMMANDS_REFUSAL_NOTICES_THE_LAYER_BELOW_THIS_EFFECT_IS_LOCKED);
                }
            }
            Some(refusal) => {
                let copy = NoticeCopy::Stroke(refusal);
                let actions = (refusal == StrokeRefusal::NoCloneSource).then(|| self.notice_choice(&copy, NoticeActionId::CloneSource,
                    NoticeRun::Dispatch(Box::new(UiAction::Invoke { command: CommandId::CloneSourceArm })), None)).into_iter().collect();
                self.raise_notice(stroke_refusal_text(refusal, self.localization()).to_string(), actions);
                self.notices.copy = Some(copy);
            }
            None => {}
        }
    }

    /// A mask-editing session ends when the brush target is no longer its mask.
    pub(super) fn end_dry_mask_session(&mut self, drawing_target: Option<SourceTarget>) {
        if self.notices.dry_mask != drawing_target {
            self.notices.dry_mask = None;
        }
    }

    /// Whether a pixel write on the active layer would land on its images or paths.
    pub(super) fn object_content(&self) -> bool {
        matches!(self.engine.document().drawing_refusal(), Some(DrawingRefusal::Object | DrawingRefusal::Vector))
    }

    /// Refuse a pixel write on image or path content with the layer's actions.
    pub(super) fn refuse_object_content(&mut self) -> bool {
        let objects = self.object_content();
        if objects { self.notify_drawing_refusal(); }
        objects
    }

    /// Explain why a content tool (Move, Lasso Fill, Gradient, Figure, Fill)
    /// has nothing to act on.
    pub(super) fn notify_drawing_refusal(&mut self) {
        if self.object_content() && let Some(layer) = self.engine.document().working.occurrence {
            return self.notify_object_refusal(layer, false);
        }
        if let Some(refusal) = self.engine.document().drawing_refusal() {
            if matches!(refusal, DrawingRefusal::Locked | DrawingRefusal::BaseLocked)
                && let Some((lock @ (layer_core::LayerLock::Position | layer_core::LayerLock::Pixels), holder)) = self.engine.document().drawing_lock_holder()
            {
                self.notify_lock_refusal(lock, holder, MessageId::COMMANDS_THE_ACTIVE_LAYER_IS_LOCKED);
                return;
            }
            self.notify(drawing_refusal_text(refusal, self.localization()).to_string());
            self.notices.copy = Some(NoticeCopy::Drawing(refusal));
        }
    }

    /// The nearest visible Paint layer, photo or painting, below the active
    /// layer.
    pub(super) fn reference_below(&self) -> Option<(OccurrenceHandle, &layer_core::Occurrence)> {
        let doc = self.engine.document();
        let scene = doc.scene();
        let index = scene.position(doc.working.occurrence?)?;
        scene.order()[index + 1..].iter().find_map(|handle| {
            let occurrence = scene.occurrence(*handle)?;
            (matches!(occurrence.kind(), LayerKind::Paint | LayerKind::Object) && doc.layer_is_visible(*handle)).then_some((*handle, occurrence))
        })
    }

    pub(super) fn use_reference_below_reason(&self) -> Option<std::sync::Arc<str>> {
        let l = self.localization();
        match self.reference_below() {
            None => Some(l.text(MessageId::COMMANDS_REFUSAL_NOTICES_NO_VISIBLE_PHOTO_OR_PAINT_LAYER_BELOW)),
            Some((_, layer)) if layer.reference => {
                Some(l.text(MessageId::COMMANDS_REFUSAL_NOTICES_THE_LAYER_BELOW_IS_ALREADY_A_REFERENCE))
            }
            Some(_) => None,
        }
    }

    pub(super) fn use_reference_below(&mut self) -> Result<(), String> {
        refused(self.use_reference_below_reason())?;
        let id = self.reference_below().ok_or_else(|| self.localization().text(NO_REFERENCE_BELOW).to_string())?.0;
        let mut references = self.engine.document().scene().references();
        references.insert(id);
        self.set_references(references)
    }

    pub(super) fn notify_missing_reference(&mut self) {
        let doc = self.engine.document();
        let scene = doc.scene();
        if !scene.references().is_empty() { return self.raise_message_notice(MessageId::RESOURCES_REFERENCE_TOOL_ALL_HIDDEN); }
        let candidate = doc.working.occurrence.and_then(|target| scene.position(target)).and_then(|index|
            scene.order()[..index].iter().rev().chain(&scene.order()[index + 1..]).find_map(|id| {
                let layer = scene.occurrence(*id)?;
                (scene.visible(*id) && matches!(layer.kind(), LayerKind::Paint | LayerKind::Object)).then_some((*id, layer.name.clone()))
            }));
        if let Some((id, name)) = candidate {
            let copy = NoticeCopy::Reference { message: MessageId::RESOURCES_REFERENCE_TOOL_UNMARKED, name };
            let action = self.notice_choice(&copy, NoticeActionId::UseReference, NoticeRun::Dispatch(Box::new(UiAction::Layer {
                action: LayerAction::Reference { id: occurrence_token(id) } })), None);
            self.raise_notice(copy.text(self.localization(), &self.tools), vec![action]);
            self.notices.copy = Some(copy);
        } else {
            self.raise_message_notice(MessageId::RESOURCES_REFERENCE_TOOL_MARK_FIRST);
        }
    }

    pub(super) fn offer_rasterizing_merge(&mut self, kind: layer_core::MergeKind, names: Vec<std::sync::Arc<str>>) {
        let label = match kind {
            layer_core::MergeKind::Down | layer_core::MergeKind::Range { .. } => CommandId::MergeDown.message_id(),
            layer_core::MergeKind::Selected => MessageId::COMMAND_MERGE_SELECTED,
            layer_core::MergeKind::Group => CommandId::MergeGroup.message_id(),
            layer_core::MergeKind::Visible => CommandId::MergeVisible.message_id(),
            layer_core::MergeKind::Flatten => CommandId::FlattenImage.message_id(),
            layer_core::MergeKind::Stamp => CommandId::StampVisible.message_id(),
        };
        let copy = NoticeCopy::Rasterizing { label, names };
        let action = self.notice_choice(&copy, NoticeActionId::Merge, NoticeRun::Bake(kind), None);
        self.raise_notice(copy.text(self.localization(), &self.tools), vec![action]);
        self.notices.copy = Some(copy);
    }
    pub(super) fn offer_flatten(&mut self, hidden: usize, names: Vec<std::sync::Arc<str>>) {
        let copy = NoticeCopy::Flatten { hidden, names };
        let action = self.notice_choice(&copy, NoticeActionId::Flatten, NoticeRun::Dispatch(Box::new(UiAction::Layer { action: LayerAction::Flatten })), None);
        self.raise_notice(copy.text(self.localization(), &self.tools), vec![action]);
        self.notices.copy = Some(copy);
    }

    fn offer_reference_below(&mut self, message: MessageId) {
        if let Some((_, layer)) = self.reference_below() {
            let copy = NoticeCopy::Reference { message, name: layer.name.clone() };
            let action = self.notice_choice(&copy, NoticeActionId::UseReference, NoticeRun::Dispatch(Box::new(UiAction::Invoke { command: CommandId::UseReferenceBelow })), None);
            self.raise_notice(copy.text(self.localization(), &self.tools), vec![action]);
            self.notices.copy = Some(copy);
        }
    }
}

#[cfg(test)]
mod localization_tests {
    use super::*;
    use crate::session::test_support::{session, Recorder};

    #[test]
    fn reference_offer_language_refresh_retains_literal_name_and_action() {
        let mut s = session(Platform::Gtk);
        let name = "日本語 { $name } 🎨";
        use layer_core::{Edit, authored::{Occurrence, OccurrenceContent, PaintSource, RecordChange}};
        let artwork=&s.engine.document().artwork;
        let paint=RecordChange::insert(&artwork.paint,PaintSource { domain:s.engine.document().composition().size,raster:Default::default(),base:None,operations:Default::default()});
        let occurrence=RecordChange::insert(&artwork.occurrences,Occurrence::new(OccurrenceContent::Paint(paint.handle),name));
        let id=occurrence.handle;let root=s.engine.document().composition().result;
        let mut stack=artwork.stacks.get(root).unwrap().clone();stack.entries.insert(1,id);
        let membership=RecordChange::replace(&artwork.stacks,root,Some(stack)).unwrap();
        s.engine.apply_edit(Edit::Batch(vec![Edit::Paint(paint),Edit::Occurrence(occurrence),Edit::Stack(membership)])).unwrap();
        s.notify_missing_reference();
        let notice = s.state.notice.as_ref().unwrap().id;
        let document = s.engine.document().clone();
        let checkpoint = s.engine.checkpoint();
        for language in UiLanguage::ALL {
            s.set_localization(Localizer::shared(language));
            let current = s.state.notice.as_ref().unwrap();
            assert_eq!(current.id, notice);
            assert_eq!(current.text, s.localization().text(MessageId::RESOURCES_REFERENCE_TOOL_UNMARKED).as_ref());
            let mut args = FluentArgs::new(); args.set("name", name);
            assert_eq!(current.actions[0].label, s.localization().format(MessageId::RESOURCES_REFERENCE_USE_LAYER, &args));
            assert!(matches!(&s.notices.actions[..], [(NoticeActionId::UseReference, NoticeRun::Dispatch(action))] if matches!(**action, UiAction::Layer { action: LayerAction::Reference { id: token } } if token == occurrence_token(id))));
            assert_eq!(s.engine.document(), &document);
            assert_eq!(s.engine.checkpoint(), checkpoint);
        }
        s.notice_action(notice, true, None).unwrap();
        assert!(s.engine.document().scene().occurrence(id).unwrap().reference);
    }

    #[test]
    fn a_stroke_waiting_on_memory_nothing_can_free_tells_the_person_once() {
        let mut s = crate::session::test_support::launched(session(Platform::Gtk));
        s.frame(1, 1).unwrap();
        let before = s.last_notice_id();
        s.engine.backend_mut().memory_refusal_next_frame = true;
        s.frame(2, 2).unwrap();
        assert_eq!(s.state.notice.as_ref().map(|notice| notice.text.as_str()), Some(s.localization().text(MessageId::COMMON_STROKE_MEMORY).as_ref()));
        let raised = s.last_notice_id();
        assert_ne!(raised, before);
        s.frame(3, 3).unwrap();
        assert_eq!(s.last_notice_id(), raised, "the same wait is not announced again");
    }

    #[test]
    fn two_refusals_in_one_frame_tell_the_person_twice() {
        let mut s = crate::session::test_support::launched(session(Platform::Gtk));
        s.frame(1, 1).unwrap();
        let before = s.last_notice_id();
        s.engine.backend_mut().memory_refusals = vec![layer_render::Refusal { stroke: layer_core::StrokeId(0), drawn: 0, hits: 0 }; 2];
        s.frame(2, 2).unwrap();
        assert_eq!(s.last_notice_id(), before + 2, "each refused operation is announced once");
        s.frame(3, 3).unwrap();
        assert_eq!(s.last_notice_id(), before + 2, "a delivered refusal is not announced again");
    }

    #[test]
    fn whole_drawing_filter_limits_are_told_once_per_new_refusal_and_not_for_a_replaced_renderer() {
        let mut s = crate::session::test_support::launched(session(Platform::Gtk));
        s.frame(1, 1).unwrap();
        let text = |s: &UiSession<Recorder>| s.state.notice.as_ref().map(|notice| notice.text.clone());
        let told = |s: &UiSession<Recorder>, message| Some(s.localization().text(message).to_string());
        s.engine.backend_mut().filter_limits = [1, 0];
        s.frame(2, 2).unwrap();
        assert_eq!(text(&s), told(&s, MessageId::DOCUMENTS_FILTER_PREVIEW_SKIPPED));
        let raised = s.last_notice_id();
        s.frame(3, 3).unwrap();
        assert_eq!(s.last_notice_id(), raised, "the same skip is not announced again");
        s.engine.backend_mut().filter_limits = [1, 1];
        s.frame(4, 4).unwrap();
        assert_eq!(text(&s), told(&s, MessageId::DOCUMENTS_FILTER_APPLY_REFUSED));
        let raised = s.last_notice_id();
        s.replace_renderer(Recorder { filter_limits: [7, 3], ..Default::default() }).unwrap();
        s.frame(5, 5).unwrap();
        assert_eq!(s.last_notice_id(), raised, "a replacement renderer's earlier refusals are not this drawing's");
    }

    #[test]
    fn notice_language_refresh_preserves_identity_action_and_dry_mask_lifetime() {
        let mut session = session(Platform::Gtk);
        let action = session.notice_choice(&NoticeCopy::Stroke(StrokeRefusal::NoCloneSource), NoticeActionId::CloneSource, NoticeRun::Dispatch(Box::new(UiAction::Invoke { command: CommandId::CloneSourceArm })), None);
        session.raise_notice(stroke_refusal_text(StrokeRefusal::NoCloneSource, session.localization()).to_string(), vec![action]);
        session.notices.copy = Some(NoticeCopy::Stroke(StrokeRefusal::NoCloneSource));
        session.notices.dry_mask = Some(SourceTarget::Coverage(layer_core::CoverageHandle::from_index(17)));
        let before = session.state.notice.clone().unwrap();
        let epoch = session.notices.epoch;
        assert!(session.set_localization(Localizer::shared(UiLanguage::Japanese)));
        let after = session.state.notice.as_ref().unwrap();
        assert_eq!(after.id, before.id);
        assert_ne!(after.text, before.text);
        assert_ne!(after.actions, before.actions);
        assert_eq!(session.notices.epoch, epoch);
        assert_eq!(session.notices.dry_mask, Some(SourceTarget::Coverage(layer_core::CoverageHandle::from_index(17))));
        assert!(matches!(&session.notices.actions[..], [(NoticeActionId::CloneSource, NoticeRun::Dispatch(action))] if matches!(**action, UiAction::Invoke { command: CommandId::CloneSourceArm })));
        session.notify("literal { $name } 🖌");
        assert!(session.set_localization(Localizer::shared(UiLanguage::English)));
        assert_eq!(session.state.notice.as_ref().unwrap().text, "literal { $name } 🖌");
        let id = session.state.notice.as_ref().unwrap().id;
        assert!(!session.update_notice_text(id - 1, "stale result".into()));
        assert!(session.update_notice_text(id, "current result".into()));
        assert_eq!(session.state.notice.as_ref().unwrap().id, id);
        assert_eq!(session.state.notice.as_ref().unwrap().text, "current result");
        session.dismiss_notice();
        assert!(!session.update_notice_text(id, "late result".into()));
    }
    #[test]
    fn stale_notice_timeouts_preserve_notices_at_the_user_boundary() {
        for platform in Platform::ALL {
            for existing in [false, true] {
                let mut s = session(platform);
                if existing { s.raise_message_notice(MessageId::COMMON_ACTION_FAILED); }
                let before = s.state.notice.clone();
                let result = s.dispatch_user_action(UiAction::Notice { id: u64::MAX, accept: false, action: None });
                assert_eq!(s.state.notice, before);
                assert!(result.is_ok());
            }
        }
    }

    #[test]
    fn refused_user_actions_raise_localized_notices_and_keep_the_session_usable() {
        for platform in Platform::ALL {
            let mut s=session(platform);s.renderer_mut().tiled_sources=true;s.set_localization(Localizer::shared(UiLanguage::Italian));
            let source=std::sync::Arc::unwrap_or_clone(layer_core::color::source::rgba8_source([8;2],|_,_|[17,33,65,255]));
            s.place_layer_source("Photo",source,None).unwrap();
            assert!(s.command(CommandId::PlacementOriginalSize).enabled);
            let before=s.engine.document().clone();let checkpoint=s.engine.checkpoint();
            let history=(s.engine.can_undo(),s.engine.can_redo());
            s.engine.backend_mut().image_affine_error=Some(layer_render::BackendError(layer_core::MEMORY_BUDGET_EXCEEDED));
            let change=s.dispatch_user_action(UiAction::Invoke {command:CommandId::PlacementOriginalSize}).unwrap();
            assert_ne!(change.regions&regions::HOST,0);
            let notice=s.state.notice.clone().unwrap();
            assert_eq!(notice.text,s.localization().text(MessageId::DOCUMENTS_REFUSAL_ADMISSION_BUDGET).as_ref());
            assert_eq!(s.engine.document(),&before);assert_eq!(s.engine.checkpoint(),checkpoint);
            assert_eq!((s.engine.can_undo(),s.engine.can_redo()),history);
            s.dispatch_user_action(UiAction::Notice {id:notice.id,accept:false,action:None}).unwrap();
            assert!(s.state.notice.is_none());
            s.engine.backend_mut().image_affine_error=None;
            s.dispatch_user_action(UiAction::Invoke {command:CommandId::PlacementOriginalSize}).unwrap();
        }
    }

    #[test]
    fn memory_and_disk_refusal_notices_follow_the_active_language() {
        for (text,message) in [
            (layer_core::MEMORY_BUDGET_EXCEEDED.to_string(),MessageId::DOCUMENTS_REFUSAL_ADMISSION_BUDGET),
            (crate::DRAWING_MEMORY_EXCEEDED.to_string(),MessageId::DOCUMENTS_TOO_LARGE_MEMORY),
            (layer_core::package::storage_budget::STORAGE_UNAVAILABLE.to_string(),MessageId::DOCUMENTS_REFUSAL_DISK_SPACE),
            (layer_core::SAVE_CAPACITY_EXCEEDED.to_string(),MessageId::DOCUMENTS_REFUSAL_SAVE_CAPACITY),
        ] {
            let mut s=session(Platform::Windows);s.set_localization(Localizer::shared(UiLanguage::Italian));
            s.notify(text);
            let notice=s.state.notice.clone().unwrap();
            assert_eq!(notice.text,s.localization().text(message).as_ref());
            s.set_localization(Localizer::shared(UiLanguage::Japanese));
            let after=s.state.notice.as_ref().unwrap();assert_eq!(after.id,notice.id);assert_eq!(after.text,s.localization().text(message).as_ref());
        }
    }

    #[test]
    fn malformed_host_reports_keep_their_error_result() {
        let mut s=session(Platform::Windows);
        assert!(s.dispatch_user_action(UiAction::MeasureHeader {height:f32::NAN,items:Vec::new(), menu: None}).is_err());
        assert!(s.state.notice.is_none());
    }

    #[test]
    fn document_memory_refusals_raise_notices_instead_of_raw_host_errors() {
        let mut s=session(Platform::Windows);s.set_localization(Localizer::shared(UiLanguage::Italian));
        s.set_host_error(Some(crate::DRAWING_MEMORY_EXCEEDED.into()));
        assert!(s.state.host_error.is_none());
        assert_eq!(s.state.notice.as_ref().unwrap().text,s.localization().text(MessageId::DOCUMENTS_TOO_LARGE_MEMORY).as_ref());
    }
}
