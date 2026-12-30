use std::collections::BTreeSet;
use fluent_bundle::{concurrent::FluentBundle, FluentArgs, FluentResource};
use crate::localization::{CATALOGS, MessageId};

use crate::localization_inventory::{inventory, requirements, Inventory};

fn validate<'a>(english: &Inventory<'a>, files: &[(&str, &'a str)], require_complete: bool) -> Result<Inventory<'a>, String> {
    let translated = inventory(files)?;
    for key in english.keys() {
        if require_complete && !translated.contains_key(key) { return Err(format!("missing canonical identity {key}")); }
    }
    for key in translated.keys() {
        let expected = requirements(key, english, &mut BTreeSet::new())?;
        let actual = requirements(key, &translated, &mut BTreeSet::new())?;
        if !actual.is_subset(&expected) { return Err(format!("unexpected variables for {key}: {actual:?}")); }
    }
    Ok(translated)
}

fn bundle(locale: &str, files: &[(&str, &str)]) -> FluentBundle<FluentResource> {
    let mut bundle = FluentBundle::new_concurrent(vec![locale.parse().unwrap()]);
    bundle.set_use_isolating(false);
    for (_, source) in files { bundle.add_resource(FluentResource::try_new((*source).to_owned()).unwrap()).unwrap(); }
    bundle
}

fn assert_formats(bundle: &FluentBundle<FluentResource>, key: &str, args: &FluentArgs<'_>) -> String {
    let (id, attribute) = key.split_once('.').map_or((key, None), |(id, attribute)| (id, Some(attribute)));
    let message = bundle.get_message(id).unwrap();
    let pattern = attribute.map(|attribute| message.get_attribute(attribute).unwrap().value()).or_else(|| message.value()).unwrap();
    let mut errors = Vec::new();
    let result = bundle.format_pattern(pattern, Some(args), &mut errors).into_owned();
    assert!(errors.is_empty(), "{key}: {errors:?}");
    result
}

#[test]
fn catalogs_have_canonical_identities_and_format_without_errors() {
    let english_files = CATALOGS.iter().find(|(locale, _)| *locale == "en").unwrap().1;
    let english = inventory(english_files).unwrap();
    for id in MessageId::ALL { assert!(english.contains_key(id.key())); }
    let long_name = "作品🎨{draft}\"İı ไทย Tiếng Việt".repeat(128);
    for (locale, files) in CATALOGS {
        let translated = validate(&english, files, true).unwrap_or_else(|error| panic!("{locale}: {error}"));
        let bundle = bundle(locale, files);
        for key in translated.keys().filter(|key| !key.starts_with('-')) {
            let variables = requirements(key, &english, &mut BTreeSet::new()).unwrap();
            for count in [0, 1, 2, 5, 11, 21, 22, 37] {
                for literal in ["画布 한글 日本語 🎨 {draft} \"quoted\"", "İı Tiếng Việt Tiếng Việt ไทย", long_name.as_str()] {
                    let mut args = FluentArgs::new();
                    for variable in &variables { args.set(variable, literal); }
                    args.set("count", count);
                    assert_formats(&bundle, key, &args);
                }
                let mut args = FluentArgs::new();
                for variable in &variables { args.set(variable, count); }
                assert_formats(&bundle, key, &args);
            }
        }
    }
}

#[test]
fn catalogs_with_a_translated_app_name_never_show_the_latin_one() {
    for (locale, files) in CATALOGS {
        let name = assert_formats(&bundle(locale, files), "common-app-name", &FluentArgs::new());
        if name.contains("Capy") { continue; }
        for (file, source) in *files {
            for line in source.lines() { assert!(!line.contains("Capy"), "{locale}/{file}: {line}"); }
        }
    }
}

#[test]
fn russian_counted_tools_follow_one_few_and_many_forms() {
    let files = CATALOGS.iter().find(|(locale, _)| *locale == "ru").unwrap().1;
    let bundle = bundle("ru", files);
    for (key, status) in [("workspace-toolbar-summary-visible", "Видна"), ("workspace-toolbar-summary-hidden", "Скрыта")] {
        for (count, suffix) in [(0, "инструментов"), (1, "инструмент"), (2, "инструмента"), (5, "инструментов"), (11, "инструментов"), (21, "инструмент"), (22, "инструмента")] {
            let mut args = FluentArgs::new();
            args.set("count", count);
            assert_eq!(assert_formats(&bundle, key, &args), format!("{count} {suffix} · {status}"));
        }
    }
    let names = ["İı {draft}", "Tiếng Việt 🎨", "ไทย\"цитата\""];
    for (count, layer, item) in [(0, "слоёв", "элементов"), (1, "слой", "элемент"), (2, "слоя", "элемента"), (5, "слоёв", "элементов"), (11, "слоёв", "элементов"), (21, "слой", "элемент"), (22, "слоя", "элемента")] {
        let mut args = FluentArgs::new();
        args.set("count", count);
        assert_eq!(assert_formats(&bundle, "toolbar-layer-count", &args), format!("{count} {layer}"));
        args.set("others", count);
        for (variable, name) in ["first", "second", "third"].into_iter().zip(names) { args.set(variable, name); }
        assert_eq!(assert_formats(&bundle, "workspace-history-list-more", &args), format!("{}, {}, {} и ещё {count} {item}", names[0], names[1], names[2]));
    }
}

#[test]
fn validator_rejects_invalid_catalogs() {
    let english = inventory(&[("en", "label = Label\nmessage = Hello { $name }\n")]).unwrap();
    for source in ["label = {\n", "label = A\nlabel = B\n", "label = A\n", "label = A\nmessage = { $other }\n", "label = A\nmessage = { missing }\n", "label = A\nmessage = { -missing }\n", "label = A\nmessage = { label.missing }\n", "label = { message }\nmessage = { label }\n"] {
        assert!(validate(&english, &[("fixture", source)], true).is_err(), "accepted {source:?}");
    }
    assert!(inventory(&[("one", "label = A"), ("two", "label = B")]).is_err());
    assert!(inventory(&[("one", "-label = A"), ("two", "-label = B")]).is_err());
}

#[test]
fn translated_patterns_can_omit_variables_and_change_plural_branches() {
    let english = inventory(&[("en", "-brand = Capy\n    .short = CC\nlabel = { -brand.short ->\n    [CC] CC\n   *[other] Capy\n}\nmessage = { $count ->\n    [one] One { $name }\n   *[other] Many { $name }\n}\n")]).unwrap();
    let translated = "-brand = Capy\n    .short = CC\nlabel = { -brand.short ->\n    [CC] CC\n   *[other] Capy\n}\nmessage = { $count ->\n    [0] None\n   *[other] Several\n}\n";
    validate(&english, &[("translation", translated)], true).unwrap();
}

#[test]
fn incomplete_drafts_are_allowed_but_shipped_catalogs_must_be_complete() {
    let english = inventory(&[("en", "label = Label\nmessage = Hello { $name }\n")]).unwrap();
    let partial = [("draft", "label = Label\n")];
    assert!(validate(&english, &partial, false).is_ok());
    assert!(validate(&english, &partial, true).is_err());
    for source in ["label = { $other }\n", "label = { message }\n", "unknown = Unknown\n"] {
        assert!(validate(&english, &[("draft", source)], false).is_err());
    }
}

#[test]
fn references_and_call_arguments_contribute_transitive_requirements() {
    let english = inventory(&[("en", "-brand = { $name }\nlabel = { -brand }\nbound = { -brand(name: \"Capy\") }\nmessage = { $count }\n")]).unwrap();
    assert_eq!(requirements("label", &english, &mut BTreeSet::new()).unwrap(), BTreeSet::from(["name".to_owned()]));
    assert_eq!(requirements("message", &english, &mut BTreeSet::new()).unwrap(), BTreeSet::from(["count".to_owned()]));
    assert!(requirements("bound", &english, &mut BTreeSet::new()).unwrap().is_empty());
    let invalid = "-brand = { $other }\nlabel = { -brand }\nbound = { -brand(name: \"Capy\") }\nmessage = { $count }\n";
    assert!(validate(&english, &[("fixture", invalid)], true).is_err());
    let invalid_branch = "-brand = Name\nlabel = Name\nbound = Name\nmessage = { $count ->\n    [one] One\n   *[other] { missing.attribute }\n}\n";
    assert!(validate(&english, &[("fixture", invalid_branch)], true).is_err());
}

#[test]
fn unsupported_functions_are_rejected_in_all_patterns_and_branches() {
    let english = inventory(&[("en", "-brand = Capy\nmessage = { $count }\n")]).unwrap();
    for source in [
        "-brand = Capy\nmessage = { NUMBER($count) }\n",
        "-brand = Capy\nmessage = { $count ->\n    [913] { UNKNOWN() }\n   *[other] Files\n}\n",
        "-brand = { UNKNOWN() }\nmessage = { $count }\n",
    ] {
        assert!(validate(&english, &[("fixture", source)], true).is_err(), "accepted {source:?}");
    }
}

#[test]
fn dynamic_arguments_remain_literal_and_formatting_errors_are_visible() {
    let files = [("fixture", "message = { $count ->\n    [0] No files\n    [one] One file: { $name }\n   *[other] { $count } files: { $name }\n}\n")];
    let bundle = bundle("en", &files);
    for count in [0, 1, 37] {
        for name in ["画布 한글 日本語 🎨 \u{2066}RTL\u{2069} { $other } \"quoted\"".to_owned(), "作品🎨{draft}\"".repeat(128)] {
            let mut args = FluentArgs::new();
            args.set("count", count);
            args.set("name", name.as_str());
            let formatted = assert_formats(&bundle, "message", &args);
            if count > 0 { assert!(formatted.contains(&name)); }
        }
    }
    let mut errors = Vec::new();
    bundle.format_pattern(bundle.get_message("message").unwrap().value().unwrap(), None, &mut errors);
    assert!(!errors.is_empty());
}

#[test]
fn unsupported_gpu_explanations_keep_native_causes_literal_in_every_catalog() {
    let cause = "Metal adapter selection: { $name } 🖌 日本語\nmax_bind_groups is 3, needs 4";
    let english = crate::Localizer::shared(crate::UiLanguage::English);
    let english_heading = english.text(MessageId::COMMON_GPU_UNSUPPORTED);
    for &language in crate::localization::SHIPPED_LANGUAGES {
        let localization = crate::Localizer::shared(language);
        let heading = localization.text(MessageId::COMMON_GPU_UNSUPPORTED);
        assert!(!heading.is_empty());
        if language != crate::UiLanguage::English { assert_ne!(heading, english_heading); }
        assert_eq!(crate::gpu_unsupported(&localization, cause), format!("{heading}\n\n{cause}"));
    }
}
