use crate::localization::{Localizer, MessageId};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const CREDITS_FILE_NAME: &str = "credits.json";
pub const CREDITS_SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CreditSection {
    Fonts,
    OpenSource,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditEntry {
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub texts: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreditsDocument {
    pub schema: u32,
    #[serde(default)]
    pub fonts: Vec<CreditEntry>,
    #[serde(default)]
    pub open_source: Vec<CreditEntry>,
    #[serde(default)]
    pub texts: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub enum CreditsStatus {
    #[default]
    Idle,
    Loading,
    Loaded(Arc<CreditsDocument>),
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CreditRowView {
    pub section: CreditSection,
    pub index: usize,
    pub title: String,
    pub subtitle: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CreditDetailView {
    pub section: CreditSection,
    pub index: usize,
    pub title: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub full_text: Arc<str>,
}

#[derive(Clone, Debug, Serialize)]
pub struct CreditsPageView {
    pub loading: bool,
    pub unavailable: bool,
    pub query: String,
    pub fonts: Vec<CreditRowView>,
    pub open_source: Vec<CreditRowView>,
    pub detail: Option<CreditDetailView>,
    pub title: String,
    pub fonts_heading: String,
    pub open_source_heading: String,
    pub search_placeholder: String,
    pub loading_label: String,
    pub unavailable_label: String,
    pub empty_label: String,
    pub version_label: String,
    pub author_label: String,
    pub license_label: String,
}

pub fn parse_credits(bytes: &[u8]) -> Option<Arc<CreditsDocument>> {
    let doc: CreditsDocument = serde_json::from_slice(bytes).ok()?;
    if doc.schema != CREDITS_SCHEMA {
        return None;
    }
    Some(Arc::new(doc))
}

impl CreditsDocument {
    pub fn entry(&self, section: CreditSection, index: usize) -> Option<&CreditEntry> {
        match section {
            CreditSection::Fonts => self.fonts.get(index),
            CreditSection::OpenSource => self.open_source.get(index),
        }
    }

    pub fn assemble_full_text(&self, entry: &CreditEntry) -> Arc<str> {
        let mut parts = Vec::with_capacity(entry.texts.len());
        for &id in &entry.texts {
            if let Some(text) = self.texts.get(id)
                && !text.trim().is_empty()
            {
                parts.push(text.as_str());
            }
        }
        Arc::from(parts.join("\n\n"))
    }
}

fn format_row(section: CreditSection, index: usize, entry: &CreditEntry) -> CreditRowView {
    let title = match entry.version.as_deref() {
        Some(version) if !version.is_empty() => format!("{} {version}", entry.name),
        _ => entry.name.clone(),
    };
    let subtitle = match (entry.author.trim(), entry.license.trim()) {
        ("", "") => String::new(),
        (author, "") => author.to_owned(),
        ("", license) => license.to_owned(),
        (author, license) => format!("{author} · {license}"),
    };
    CreditRowView {
        section,
        index,
        title,
        subtitle,
    }
}

fn entry_matches(entry: &CreditEntry, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let mut haystack = String::new();
    for part in [
        entry.name.as_str(),
        entry.version.as_deref().unwrap_or(""),
        entry.author.as_str(),
        entry.license.as_str(),
    ] {
        if !part.is_empty() {
            haystack.push_str(part);
            haystack.push(' ');
        }
    }
    crate::search::normalize(&haystack).contains(query)
}

impl CreditsPageView {
    pub fn build(
        status: &CreditsStatus,
        query: &str,
        selected: Option<&(CreditSection, usize, Arc<str>)>,
        localizer: &Localizer,
    ) -> Self {
        let normalized_query = crate::search::normalize(query.trim());
        let (loading, unavailable, fonts, open_source, detail) = match status {
            CreditsStatus::Idle | CreditsStatus::Loading => (true, false, Vec::new(), Vec::new(), None),
            CreditsStatus::Unavailable => (false, true, Vec::new(), Vec::new(), None),
            CreditsStatus::Loaded(doc) => {
                let fonts = doc
                    .fonts
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| entry_matches(entry, &normalized_query))
                    .map(|(index, entry)| format_row(CreditSection::Fonts, index, entry))
                    .collect();
                let open_source = doc
                    .open_source
                    .iter()
                    .enumerate()
                    .filter(|(_, entry)| entry_matches(entry, &normalized_query))
                    .map(|(index, entry)| format_row(CreditSection::OpenSource, index, entry))
                    .collect();
                let detail = selected.and_then(|(section, index, full_text)| {
                    let entry = doc.entry(*section, *index)?;
                    let version = entry.version.clone().unwrap_or_default();
                    let title = if version.is_empty() {
                        entry.name.clone()
                    } else {
                        format!("{} {version}", entry.name)
                    };
                    Some(CreditDetailView {
                        section: *section,
                        index: *index,
                        title,
                        version,
                        author: entry.author.clone(),
                        license: entry.license.clone(),
                        full_text: Arc::clone(full_text),
                    })
                });
                (false, false, fonts, open_source, detail)
            }
        };

        Self {
            loading,
            unavailable,
            query: query.to_owned(),
            fonts,
            open_source,
            detail,
            title: localizer.text(MessageId::SETTINGS_CREDITS).to_string(),
            fonts_heading: localizer.text(MessageId::SETTINGS_CREDITS_FONTS).to_string(),
            open_source_heading: localizer.text(MessageId::SETTINGS_CREDITS_OPEN_SOURCE).to_string(),
            search_placeholder: localizer.text(MessageId::SETTINGS_CREDITS_SEARCH).to_string(),
            loading_label: localizer.text(MessageId::SETTINGS_CREDITS_LOADING).to_string(),
            unavailable_label: localizer.text(MessageId::SETTINGS_CREDITS_UNAVAILABLE).to_string(),
            empty_label: localizer.text(MessageId::SETTINGS_CREDITS_EMPTY).to_string(),
            version_label: localizer.text(MessageId::SETTINGS_VERSION).to_string(),
            author_label: localizer.text(MessageId::SETTINGS_CREDITS_AUTHOR).to_string(),
            license_label: localizer.text(MessageId::SETTINGS_CREDITS_LICENSE).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localization::UiLanguage;

    #[test]
    fn parses_credits_filters_entries_and_assembles_verbatim_text() {
        let json = br#"{
          "schema": 1,
          "fonts": [
            {
              "name": "Sample Sans",
              "version": "1.2",
              "author": "Sample Authors",
              "license": "SIL Open Font License 1.1",
              "texts": [0, 1]
            }
          ],
          "open_source": [
            {
              "name": "tiny-crate",
              "version": "0.3.0",
              "author": "",
              "license": "MIT",
              "texts": [2]
            }
          ],
          "texts": [
            "Copyright 2025 Sample Authors, with Reserved Font Name 'Sample'.",
            "SIL OPEN FONT LICENSE Version 1.1\nFull verbatim OFL.",
            "MIT License\nPermission is hereby granted."
          ]
        }"#;

        let doc = parse_credits(json).expect("valid credits json");
        let loc = Localizer::shared(UiLanguage::English);
        let status = CreditsStatus::Loaded(Arc::clone(&doc));

        let all = CreditsPageView::build(&status, "", None, &loc);
        assert!(!all.loading && !all.unavailable);
        assert_eq!(all.fonts.len(), 1);
        assert_eq!(all.fonts[0].title, "Sample Sans 1.2");
        assert_eq!(all.fonts[0].subtitle, "Sample Authors · SIL Open Font License 1.1");
        assert_eq!(all.open_source.len(), 1);
        assert_eq!(all.open_source[0].subtitle, "MIT");

        let filtered = CreditsPageView::build(&status, "ofl", None, &loc);
        assert_eq!(filtered.fonts.len(), 0);
        let filtered_font = CreditsPageView::build(&status, "sample", None, &loc);
        assert_eq!(filtered_font.fonts.len(), 1);
        assert_eq!(filtered_font.open_source.len(), 0);

        let selected_text = doc.assemble_full_text(doc.entry(CreditSection::Fonts, 0).unwrap());
        let selected = (CreditSection::Fonts, 0, Arc::clone(&selected_text));
        let detail_view = CreditsPageView::build(&status, "", Some(&selected), &loc);
        let detail = detail_view.detail.expect("detail populated");
        assert_eq!(detail.title, "Sample Sans 1.2");
        assert!(Arc::ptr_eq(&detail.full_text, &selected_text));
        assert!(detail.full_text.contains("Reserved Font Name 'Sample'"));
        assert!(detail.full_text.contains("Full verbatim OFL."));
    }

    #[test]
    fn rejects_wrong_schema_and_handles_unavailable_status() {
        assert!(parse_credits(br#"{"schema":99,"fonts":[],"open_source":[],"texts":[]}"#).is_none());
        assert!(parse_credits(b"not json").is_none());

        let loc = Localizer::shared(UiLanguage::English);
        let missing = CreditsPageView::build(&CreditsStatus::Unavailable, "", None, &loc);
        assert!(missing.unavailable);
        assert!(!missing.loading);
        assert!(!missing.unavailable_label.is_empty());
    }
}
