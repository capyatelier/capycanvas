use super::{GalleryAction, GalleryRef};
use crate::{DialogIntent, DialogPrimary, FluentArgs, Localizer, MessageId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

pub const GALLERY_IMPORT_SUMMARY_DIALOG_SIZE: [f32; 2] = [464.0, 520.0];
pub const GALLERY_IMPORT_SUMMARY_COLLAPSED_LIMIT: usize = 3;
pub const MAX_SEEN_IMPORT_REPORTS: usize = 4096;
pub const MAX_SEEN_IMPORT_REPORTS_BYTES: u64 = 4 * 1024 * 1024;
const MAX_SEEN_IMPORT_REPORT_KEY_LEN: usize = 128;

pub fn is_system_import_file(name: &str) -> bool {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    base.eq_ignore_ascii_case(".DS_Store")
        || base.eq_ignore_ascii_case("Thumbs.db")
        || base.starts_with("._")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GalleryImportFileKind {
    Capy,
    Psd,
    Svg,
    Image,
    Unsupported,
}

pub fn classify_import_file_kind(file_name: &str, prefix: &[u8]) -> GalleryImportFileKind {
    if prefix.starts_with(b"8BPS") || prefix.starts_with(b"CSFCHUNK") {
        return GalleryImportFileKind::Psd;
    }
    if prefix.starts_with(b"SQLite format 3\0") {
        return GalleryImportFileKind::Unsupported;
    }
    if layer_color::photo::has_photo_signature(prefix) {
        return GalleryImportFileKind::Image;
    }
    if layer_svg::sniff_svg(prefix) {
        return GalleryImportFileKind::Svg;
    }
    let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name);
    let ext = base.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    if ext.eq_ignore_ascii_case("capy") {
        return GalleryImportFileKind::Capy;
    }
    if ext.eq_ignore_ascii_case("psd")
        || ext.eq_ignore_ascii_case("psb")
        || ext.eq_ignore_ascii_case("clip")
        || ext.eq_ignore_ascii_case("procreate")
    {
        return GalleryImportFileKind::Psd;
    }
    if ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz") {
        return GalleryImportFileKind::Svg;
    }
    if !ext.is_empty()
        && layer_color::photo::extensions().any(|supported| ext.eq_ignore_ascii_case(supported))
    {
        return GalleryImportFileKind::Image;
    }
    if (ext.is_empty() || ext.eq_ignore_ascii_case("bin")) && prefix.starts_with(b"PK\x03\x04") {
        return GalleryImportFileKind::Capy;
    }
    GalleryImportFileKind::Unsupported
}

pub fn listed_import_kind(file_name: &str) -> Option<GalleryImportFileKind> {
    if file_name.starts_with('.') || is_system_import_file(file_name) {
        return None;
    }
    match classify_import_file_kind(file_name, &[]) {
        kind @ (GalleryImportFileKind::Psd | GalleryImportFileKind::Svg | GalleryImportFileKind::Image) => Some(kind),
        GalleryImportFileKind::Capy | GalleryImportFileKind::Unsupported => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GalleryImportGroupKind {
    WithChanges,
    WithAllLayers,
    CouldNotImport,
    NotDrawingsOrImages,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GalleryImportFileOutcome {
    ImportedWithChanges {
        target: GalleryRef,
        name: String,
        summary: String,
        has_notes: bool,
    },
    ImportedClean {
        target: GalleryRef,
        name: String,
    },
    Failed {
        file_name: String,
        reason: String,
    },
    Cancelled {
        file_name: String,
    },
    Unsupported {
        file_name: String,
    },
}

impl GalleryImportFileOutcome {
    pub fn group(&self) -> GalleryImportGroupKind {
        match self {
            Self::ImportedWithChanges { .. } => GalleryImportGroupKind::WithChanges,
            Self::ImportedClean { .. } => GalleryImportGroupKind::WithAllLayers,
            Self::Failed { .. } | Self::Cancelled { .. } => GalleryImportGroupKind::CouldNotImport,
            Self::Unsupported { .. } => GalleryImportGroupKind::NotDrawingsOrImages,
        }
    }

    pub fn is_imported(&self) -> bool {
        matches!(self, Self::ImportedWithChanges { .. } | Self::ImportedClean { .. })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GalleryImportBatchResult {
    pub files: Vec<GalleryImportFileOutcome>,
    pub cancelled: bool,
}

impl GalleryImportBatchResult {
    pub fn imported_count(&self) -> usize {
        self.files.iter().filter(|file| file.is_imported()).count()
    }

    pub fn total_files(&self) -> usize {
        self.files.len()
    }

    pub fn count_in(&self, group: GalleryImportGroupKind) -> usize {
        self.files.iter().filter(|file| file.group() == group).count()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryImportProgressState {
    pub batch_id: u64,
    pub completed: usize,
    pub total: usize,
    pub current_name: String,
    pub quiet: bool,
}

impl GalleryImportProgressState {
    pub fn view(&self, localization: &Localizer) -> GalleryImportProgressView {
        GalleryImportProgressView::new(MessageId::GALLERY_IMPORT_PROGRESS, GalleryAction::CancelImport, self.completed, self.total, localization)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GalleryImportProgressView {
    pub label: String,
    pub cancel_label: Arc<str>,
    pub cancel: GalleryAction,
    pub fraction: f32,
    pub current: usize,
    pub total: usize,
}

impl GalleryImportProgressView {
    pub fn of_saves([completed, total]: [usize; 2], localization: &Localizer) -> Self {
        Self::new(MessageId::GALLERY_SAVE_PROGRESS, GalleryAction::CancelSaves, completed, total, localization)
    }

    pub(super) fn new(message: MessageId, cancel: GalleryAction, completed: usize, total: usize, localization: &Localizer) -> Self {
        let total = total.max(1);
        let current = completed.saturating_add(1).min(total);
        let mut args = FluentArgs::new();
        args.set("current", current);
        args.set("total", total);
        Self {
            label: localization.format(message, &args),
            cancel_label: localization.text(MessageId::COMMON_CANCEL),
            cancel,
            fraction: (completed as f32 / total as f32).clamp(0.0, 1.0),
            current,
            total,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GalleryImportSummaryItemView {
    pub label: String,
    pub detail: String,
    pub target: Option<GalleryRef>,
    pub open_report: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GalleryImportSummaryGroupView {
    pub kind: GalleryImportGroupKind,
    pub heading: Arc<str>,
    pub count: usize,
    pub count_label: String,
    pub warning: bool,
    pub expanded: bool,
    pub items: Vec<GalleryImportSummaryItemView>,
    pub show_all_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GalleryImportSummaryView {
    pub dialog: DialogIntent,
    pub title: String,
    pub subtitle: String,
    pub done_label: Arc<str>,
    pub groups: Vec<GalleryImportSummaryGroupView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryImportSummaryState {
    pub result: GalleryImportBatchResult,
    pub expanded: BTreeSet<GalleryImportGroupKind>,
    pub show_all: BTreeSet<GalleryImportGroupKind>,
}

impl GalleryImportSummaryState {
    pub fn new(result: GalleryImportBatchResult) -> Self {
        let mut expanded = BTreeSet::new();
        if result.count_in(GalleryImportGroupKind::WithChanges) > 0 {
            expanded.insert(GalleryImportGroupKind::WithChanges);
        }
        if result.count_in(GalleryImportGroupKind::CouldNotImport) > 0 {
            expanded.insert(GalleryImportGroupKind::CouldNotImport);
        }
        if expanded.is_empty() {
            if result.count_in(GalleryImportGroupKind::WithAllLayers) > 0 {
                expanded.insert(GalleryImportGroupKind::WithAllLayers);
            } else if result.count_in(GalleryImportGroupKind::NotDrawingsOrImages) > 0 {
                expanded.insert(GalleryImportGroupKind::NotDrawingsOrImages);
            }
        }
        Self {
            result,
            expanded,
            show_all: BTreeSet::new(),
        }
    }

    pub fn toggle_group(&mut self, group: GalleryImportGroupKind) {
        if !self.expanded.remove(&group) {
            self.expanded.insert(group);
        }
    }

    pub fn show_all_group(&mut self, group: GalleryImportGroupKind) {
        self.expanded.insert(group);
        self.show_all.insert(group);
    }

    pub fn view(&self, localization: &Localizer) -> GalleryImportSummaryView {
        let mut title_args = FluentArgs::new();
        title_args.set("count", self.result.imported_count());
        let title = localization.format(MessageId::GALLERY_IMPORT_SUMMARY_TITLE, &title_args);

        let mut subtitle_args = FluentArgs::new();
        subtitle_args.set("count", self.result.total_files());
        let subtitle = localization.format(MessageId::GALLERY_IMPORT_SUMMARY_SUBTITLE, &subtitle_args);

        let cancelled_reason = localization.text(MessageId::GALLERY_IMPORT_REASON_CANCELLED);
        let group_order = [
            (
                GalleryImportGroupKind::WithChanges,
                MessageId::GALLERY_IMPORT_SUMMARY_WITH_CHANGES,
                true,
            ),
            (
                GalleryImportGroupKind::WithAllLayers,
                MessageId::GALLERY_IMPORT_SUMMARY_WITH_ALL_LAYERS,
                false,
            ),
            (
                GalleryImportGroupKind::CouldNotImport,
                MessageId::GALLERY_IMPORT_SUMMARY_FAILED,
                false,
            ),
            (
                GalleryImportGroupKind::NotDrawingsOrImages,
                MessageId::GALLERY_IMPORT_SUMMARY_UNSUPPORTED,
                false,
            ),
        ];

        let mut groups = Vec::new();
        for (kind, heading_id, warning) in group_order {
            let matching: Vec<&GalleryImportFileOutcome> = self
                .result
                .files
                .iter()
                .filter(|file| file.group() == kind)
                .collect();
            if matching.is_empty() {
                continue;
            }
            let count = matching.len();
            let expanded = self.expanded.contains(&kind);
            let show_all = self.show_all.contains(&kind);
            let visible_count = if show_all || count <= GALLERY_IMPORT_SUMMARY_COLLAPSED_LIMIT {
                count
            } else {
                GALLERY_IMPORT_SUMMARY_COLLAPSED_LIMIT
            };
            let items = matching
                .iter()
                .take(visible_count)
                .map(|file| match file {
                    GalleryImportFileOutcome::ImportedWithChanges {
                        target,
                        name,
                        summary,
                        ..
                    } => GalleryImportSummaryItemView {
                        label: name.clone(),
                        detail: summary.clone(),
                        target: Some(target.clone()),
                        open_report: true,
                    },
                    GalleryImportFileOutcome::ImportedClean { target, name } => {
                        GalleryImportSummaryItemView {
                            label: name.clone(),
                            detail: String::new(),
                            target: Some(target.clone()),
                            open_report: false,
                        }
                    }
                    GalleryImportFileOutcome::Failed { file_name, reason } => {
                        GalleryImportSummaryItemView {
                            label: file_name.clone(),
                            detail: reason.clone(),
                            target: None,
                            open_report: false,
                        }
                    }
                    GalleryImportFileOutcome::Cancelled { file_name } => {
                        GalleryImportSummaryItemView {
                            label: file_name.clone(),
                            detail: cancelled_reason.to_string(),
                            target: None,
                            open_report: false,
                        }
                    }
                    GalleryImportFileOutcome::Unsupported { file_name } => {
                        GalleryImportSummaryItemView {
                            label: file_name.clone(),
                            detail: String::new(),
                            target: None,
                            open_report: false,
                        }
                    }
                })
                .collect();

            let show_all_label = (expanded && visible_count < count).then(|| {
                let mut args = FluentArgs::new();
                args.set("count", count);
                localization.format(MessageId::GALLERY_IMPORT_SUMMARY_SHOW_ALL, &args)
            });

            groups.push(GalleryImportSummaryGroupView {
                kind,
                heading: localization.text(heading_id),
                count,
                count_label: count.to_string(),
                warning,
                expanded,
                items,
                show_all_label,
            });
        }

        GalleryImportSummaryView {
            dialog: DialogIntent::editor(Some(DialogPrimary::Close)),
            title,
            subtitle,
            done_label: localization.text(MessageId::COMMON_DONE),
            groups,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenImportReports {
    #[serde(default)]
    pub seen: Vec<String>,
}

impl SeenImportReports {
    fn trim_to_caps(&mut self) {
        if self.seen.len() > MAX_SEEN_IMPORT_REPORTS {
            let excess = self.seen.len() - MAX_SEEN_IMPORT_REPORTS;
            self.seen.drain(0..excess);
        }
        while !self.seen.is_empty() {
            let Ok(bytes) = serde_json::to_vec(self) else {
                self.seen.remove(0);
                continue;
            };
            if bytes.len() as u64 <= MAX_SEEN_IMPORT_REPORTS_BYTES {
                break;
            }
            self.seen.remove(0);
        }
    }

    pub fn parse_lenient(bytes: &[u8]) -> Self {
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
            return Self::default();
        };
        let Some(entries) = value.get("seen").and_then(|v| v.as_array()) else {
            return Self::default();
        };
        let mut seen = Vec::new();
        let mut dedup = BTreeSet::new();
        for entry in entries {
            let Some(id) = entry.as_str() else {
                continue;
            };
            if id.is_empty()
                || id.len() > MAX_SEEN_IMPORT_REPORT_KEY_LEN
                || id.chars().any(char::is_control)
            {
                continue;
            }
            if dedup.insert(id.to_owned()) {
                seen.push(id.to_owned());
            }
        }
        let mut store = Self { seen };
        store.trim_to_caps();
        store
    }

    pub fn contains(&self, id: &str) -> bool {
        self.seen.iter().any(|existing| existing == id)
    }

    pub fn mark_seen(&mut self, id: impl Into<String>) -> bool {
        let id = id.into();
        if id.is_empty()
            || id.len() > MAX_SEEN_IMPORT_REPORT_KEY_LEN
            || id.chars().any(char::is_control)
            || self.contains(&id)
        {
            return false;
        }
        self.seen.push(id);
        self.trim_to_caps();
        true
    }

    pub fn merge_loaded(&mut self, loaded: SeenImportReports) {
        let mut merged = Vec::with_capacity(loaded.seen.len() + self.seen.len());
        let mut dedup = HashSet::new();
        for id in loaded.seen.into_iter().chain(self.seen.drain(..)) {
            if dedup.insert(id.clone()) {
                merged.push(id);
            }
        }
        self.seen = merged;
        self.trim_to_caps();
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let mut bounded = self.clone();
        bounded.trim_to_caps();
        let bytes = serde_json::to_vec(&bounded).map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MAX_SEEN_IMPORT_REPORTS_BYTES {
            return Err("Seen import reports store exceeds size limit".into());
        }
        Ok(bytes)
    }
}
