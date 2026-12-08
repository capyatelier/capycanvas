use layer_core::{
    BlendSpace, Document,
    authored::{ImportReportRecord, PortableId},
    color::{DocumentColor, source::SourceImage},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

pub use layer_core::authored::{
    ImportDocumentExtras as DocumentExtrasCounts, ImportReportGroup as ReportGroup,
    ImportReportItem as ReportItem, ImportReportKind as ReportKind, ImportStyleKind as StyleKind,
    ImportSubstitutedBlend as SubstitutedBlend,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub source_name: String,
    #[serde(default)]
    pub items: Vec<ReportItem>,
    #[serde(default)]
    pub extras: DocumentExtrasCounts,
    #[serde(default)]
    pub has_saved_composite: bool,
}

impl ImportReport {
    pub fn is_clean(&self) -> bool {
        self.items.is_empty() && self.extras.is_empty()
    }

    pub fn has_not_imported(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.kind.group() == ReportGroup::NotImported)
    }

    pub fn items_in(&self, group: ReportGroup) -> impl Iterator<Item = &ReportItem> {
        self.items
            .iter()
            .filter(move |item| item.kind.group() == group)
    }

    pub fn notes_for_occurrence(&self, id: PortableId) -> Vec<ReportKind> {
        let mut notes = Vec::new();
        for item in &self.items {
            if item.occurrence_id == Some(id)
                && item.kind.group() == ReportGroup::NotImported
                && !notes.contains(&item.kind)
            {
                notes.push(item.kind.clone());
            }
        }
        notes
    }

    pub fn marked_occurrence_ids(&self) -> BTreeSet<PortableId> {
        self.items
            .iter()
            .filter(|item| item.kind.group() == ReportGroup::NotImported)
            .filter_map(|item| item.occurrence_id)
            .collect()
    }

    pub fn push_document(&mut self, kind: ReportKind) {
        self.items.push(ReportItem {
            kind: kind.bounded(),
            occurrence_id: None,
            layer_name: None,
            hidden: false,
            fonts: Vec::new(),
        });
    }

    pub fn push_layer(
        &mut self,
        kind: ReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
    ) {
        self.items.push(ReportItem {
            kind: kind.bounded(),
            occurrence_id,
            layer_name: Some(layer_core::authored::bound_report_string(&layer_name)),
            hidden,
            fonts: Vec::new(),
        });
    }

    pub fn push_text_layer(
        &mut self,
        kind: ReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
        fonts: Vec<String>,
    ) {
        self.items.push(ReportItem {
            kind: kind.bounded(),
            occurrence_id,
            layer_name: Some(layer_core::authored::bound_report_string(&layer_name)),
            hidden,
            fonts: fonts
                .into_iter()
                .take(layer_core::authored::MAX_REPORT_ITEM_LIST)
                .map(|f| layer_core::authored::bound_report_string(&f))
                .collect(),
        });
    }

    pub fn to_record(&self, composition: layer_core::authored::CompositionHandle) -> ImportReportRecord {
        ImportReportRecord {
            composition,
            source_name: layer_core::authored::bound_report_string(&self.source_name),
            items: self
                .items
                .iter()
                .map(|item| ReportItem {
                    kind: item.kind.clone().bounded(),
                    occurrence_id: item.occurrence_id,
                    layer_name: item
                        .layer_name
                        .as_deref()
                        .map(layer_core::authored::bound_report_string),
                    hidden: item.hidden,
                    fonts: item
                        .fonts
                        .iter()
                        .take(layer_core::authored::MAX_REPORT_ITEM_LIST)
                        .map(|f| layer_core::authored::bound_report_string(f))
                        .collect(),
                })
                .collect(),
            extras: self.extras.clone(),
            has_saved_composite: self.has_saved_composite,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SavedComposite {
    pub image: Arc<SourceImage>,
    pub color: DocumentColor,
    pub blend: BlendSpace,
}

#[derive(Clone, Debug)]
pub struct PsdImportOutcome {
    pub document: Document,
    pub report: ImportReport,
    pub saved_composite: Option<SavedComposite>,
}
