use layer_core::{
    Document,
    authored::{
        CompositionHandle, ImportDocumentExtras, ImportReportGroup, ImportReportItem,
        ImportReportKind, ImportReportRecord, MAX_REPORT_ITEM_LIST, PortableId,
        bound_report_string,
    },
};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SvgImportReport {
    pub source_name: String,
    pub items: Vec<ImportReportItem>,
    pub extras: ImportDocumentExtras,
}

impl SvgImportReport {
    pub fn is_clean(&self) -> bool {
        self.items.is_empty() && self.extras.is_empty()
    }

    pub fn has_not_imported(&self) -> bool {
        self.items
            .iter()
            .any(|item| item.kind.group() == ImportReportGroup::NotImported)
    }

    pub fn notes_for_occurrence(&self, id: PortableId) -> Vec<ImportReportKind> {
        let mut notes = Vec::new();
        for item in &self.items {
            if item.occurrence_id == Some(id)
                && item.kind.group() == ImportReportGroup::NotImported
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
            .filter(|item| item.kind.group() == ImportReportGroup::NotImported)
            .filter_map(|item| item.occurrence_id)
            .collect()
    }

    pub fn push_document(&mut self, kind: ImportReportKind) {
        let bounded = kind.bounded();
        if self
            .items
            .iter()
            .any(|i| i.occurrence_id.is_none() && i.layer_name.is_none() && i.kind == bounded)
        {
            return;
        }
        self.items.push(ImportReportItem {
            kind: bounded,
            occurrence_id: None,
            layer_name: None,
            hidden: false,
            fonts: Vec::new(),
        });
    }

    pub fn push_layer(
        &mut self,
        kind: ImportReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
    ) {
        let bounded = kind.bounded();
        let name = Some(bound_report_string(&layer_name));
        if self
            .items
            .iter()
            .any(|i| i.occurrence_id == occurrence_id && i.layer_name == name && i.kind == bounded)
        {
            return;
        }
        self.items.push(ImportReportItem {
            kind: bounded,
            occurrence_id,
            layer_name: name,
            hidden,
            fonts: Vec::new(),
        });
    }

    pub fn push_text_layer(
        &mut self,
        kind: ImportReportKind,
        occurrence_id: Option<PortableId>,
        layer_name: String,
        hidden: bool,
        fonts: Vec<String>,
    ) {
        self.items.push(ImportReportItem {
            kind: kind.bounded(),
            occurrence_id,
            layer_name: Some(bound_report_string(&layer_name)),
            hidden,
            fonts: fonts
                .into_iter()
                .take(MAX_REPORT_ITEM_LIST)
                .map(|f| bound_report_string(&f))
                .collect(),
        });
    }

    pub fn to_record(&self, composition: CompositionHandle) -> ImportReportRecord {
        ImportReportRecord {
            composition,
            source_name: bound_report_string(&self.source_name),
            items: self.items.clone(),
            extras: self.extras.clone(),
            has_saved_composite: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SvgImportOutcome {
    pub document: Document,
    pub report: SvgImportReport,
}
