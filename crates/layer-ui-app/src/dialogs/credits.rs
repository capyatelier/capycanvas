use ctk::TextFieldEvent;
use layer_ui::{CreditSection, PreferenceAction, PreferencesView, UiAction};
use layer_ui_kit::components::form::{
    Caption, Form, FormBlock, FormControl, FormEntry, FormHost, FormRow, FormTarget, FormValue,
};

use crate::panels::CopyTarget;

use super::{Activation, DialogItem as D, cell, cells, entry};

fn preference(action: PreferenceAction) -> UiAction {
    UiAction::Preferences { action }
}

pub(super) fn field_values<'a>(view: &'a PreferencesView) -> Option<(D, FormValue<'a>)> {
    let credits = view.credits.as_ref()?;
    if let Some(detail) = &credits.detail {
        return Some((D::CreditLicenseText, FormValue::Document(&detail.full_text)));
    }
    (!credits.loading && !credits.unavailable)
        .then(|| (D::CreditsSearch, FormValue::Search(&credits.query)))
}

pub(super) fn activate(view: &PreferencesView, item: D, target: FormTarget) -> Option<Activation> {
    let credits = view.credits.as_ref()?;
    match (item, target) {
        (D::CreditsFonts, FormTarget::Option(index)) => {
            let row = credits.fonts.get(index)?;
            Some(Activation::Action(preference(PreferenceAction::OpenCredit {
                section: CreditSection::Fonts,
                index: row.index,
            })))
        }
        (D::CreditsOpenSource, FormTarget::Option(index)) => {
            let row = credits.open_source.get(index)?;
            Some(Activation::Action(preference(PreferenceAction::OpenCredit {
                section: CreditSection::OpenSource,
                index: row.index,
            })))
        }
        (D::CreditCopy, _) => {
            let detail = credits.detail.as_ref()?;
            Some(Activation::Copy {
                text: detail.full_text.to_string(),
                target: CopyTarget::CreditLicense,
            })
        }
        _ => None,
    }
}

pub(super) fn commit(item: D, event: &TextFieldEvent) -> Option<UiAction> {
    match (item, event) {
        (D::CreditsSearch, TextFieldEvent::Edited(query)) => {
            Some(preference(PreferenceAction::SearchCredits { query: query.clone() }))
        }
        _ => None,
    }
}

pub(super) fn form<'a>(view: &'a PreferencesView, fields: &'a FormHost<D>) -> Option<Form<'a, D>> {
    let credits = view.credits.as_ref()?;
    if let Some(detail) = &credits.detail {
        let mut blocks = Vec::new();
        if !detail.version.is_empty() {
            blocks.push(FormBlock::Row(FormRow {
                id: D::CreditMeta(0),
                label: &credits.version_label,
                description: "",
                control: FormControl::Value(&detail.version),
                enabled: true,
            }));
        }
        if !detail.author.is_empty() {
            blocks.push(FormBlock::Row(FormRow {
                id: D::CreditMeta(1),
                label: &credits.author_label,
                description: "",
                control: FormControl::WrappedValue(&detail.author),
                enabled: true,
            }));
        }
        if !detail.license.is_empty() {
            blocks.push(FormBlock::Row(FormRow {
                id: D::CreditMeta(2),
                label: &credits.license_label,
                description: "",
                control: FormControl::WrappedValue(&detail.license),
                enabled: true,
            }));
        }
        blocks.push(FormBlock::Document {
            id: D::CreditLicenseText,
            text: fields.document(D::CreditLicenseText),
        });
        return Some(Form { blocks });
    }
    if credits.loading {
        return Some(Form {
            blocks: vec![FormBlock::Note(&credits.loading_label)],
        });
    }
    if credits.unavailable {
        return Some(Form {
            blocks: vec![FormBlock::Note(&credits.unavailable_label)],
        });
    }
    let mut blocks = vec![cells(vec![cell(
        D::CreditsSearch,
        "",
        FormControl::Field {
            field: fields.field(D::CreditsSearch),
            placeholder: &credits.search_placeholder,
            unit: "",
            steps: false,
        },
        Caption::Hidden,
        1.0,
    )])];
    if credits.fonts.is_empty() && credits.open_source.is_empty() {
        blocks.push(FormBlock::Lead(&credits.empty_label));
        return Some(Form { blocks });
    }
    if !credits.fonts.is_empty() {
        blocks.push(FormBlock::Heading(&credits.fonts_heading));
        blocks.push(FormBlock::Destinations {
            id: D::CreditsFonts,
            entries: credits
                .fonts
                .iter()
                .map(|row| FormEntry {
                    detail: &row.subtitle,
                    ..entry(&row.title)
                })
                .collect(),
        });
    }
    if !credits.open_source.is_empty() {
        blocks.push(FormBlock::Heading(&credits.open_source_heading));
        blocks.push(FormBlock::Destinations {
            id: D::CreditsOpenSource,
            entries: credits
                .open_source
                .iter()
                .map(|row| FormEntry {
                    detail: &row.subtitle,
                    ..entry(&row.title)
                })
                .collect(),
        });
    }
    Some(Form { blocks })
}
