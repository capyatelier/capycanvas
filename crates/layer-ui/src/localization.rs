use std::{collections::HashMap, sync::{Arc, OnceLock}};
use fluent_bundle::{concurrent::FluentBundle, FluentResource};
pub use fluent_bundle::FluentArgs;
use serde::{Deserialize, Serialize};
use unic_langid::LanguageIdentifier;

include!(concat!(env!("OUT_DIR"), "/localization_catalogs.rs"));

pub const SHIPPED_LANGUAGES: &[UiLanguage] = &UiLanguage::ALL;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub enum LanguagePreference {
    #[default] System,
    Explicit(UiLanguage),
}

/// Converts POSIX locale spelling to a language tag at the platform boundary.
pub fn normalize_language_tag(tag: &str) -> String {
    let tag = tag.trim();
    let (base, modifier) = tag.split_once('@').unwrap_or((tag, ""));
    let base = base.split('.').next().unwrap_or("");
    if base.eq_ignore_ascii_case("C") || base.eq_ignore_ascii_case("POSIX") { return "en".to_owned(); }
    let normalized = base.replace('_', "-");
    let script = match modifier.to_ascii_lowercase().as_str() {
        "latin" | "latn" => Some("Latn"), "cyrillic" | "cyrl" => Some("Cyrl"),
        "hans" => Some("Hans"), "hant" => Some("Hant"), "thai" => Some("Thai"), _ => None,
    };
    let Ok(mut id) = normalized.parse::<LanguageIdentifier>() else { return normalized; };
    if let Some(script) = script { id.script = Some(script.parse().unwrap()); }
    id.to_string()
}

pub fn resolve_language(preference: LanguagePreference, preferred_tags: &[&str]) -> UiLanguage {
    if let LanguagePreference::Explicit(language) = preference { return language; }
    preferred_tags.iter().find_map(|tag| matching_language(tag)).unwrap_or(UiLanguage::English)
}

pub fn resolve_launch_language(preference: LanguagePreference, preferred_tags: &[&str]) -> UiLanguage {
    resolve_available_language(preference, preferred_tags, SHIPPED_LANGUAGES)
}

fn resolve_available_language(preference: LanguagePreference, preferred_tags: &[&str], available: &[UiLanguage]) -> UiLanguage {
    if let LanguagePreference::Explicit(language) = preference
        && available.contains(&language)
    { return language; }
    preferred_tags.iter().filter_map(|tag| matching_language(tag)).find(|language| available.contains(language)).unwrap_or(UiLanguage::English)
}

fn matching_language(tag: &str) -> Option<UiLanguage> {
    let id = normalize_language_tag(tag).parse::<LanguageIdentifier>().ok()?;
    let script = id.script.map(|s| s.to_string());
    if id.language.as_str() == "zh" {
        return match script.as_deref() {
        Some("Hans") => Some(UiLanguage::SimplifiedChinese),
        Some("Hant") => Some(UiLanguage::TraditionalChinese),
        Some(_) => None,
        None => Some(if id.region.is_some_and(|r| matches!(r.as_str(), "TW" | "HK" | "MO")) { UiLanguage::TraditionalChinese } else { UiLanguage::SimplifiedChinese }),
        };
    }
    UiLanguage::ALL.into_iter().find(|language| {
        language.tag().split('-').next() == Some(id.language.as_str())
            && script.as_deref().is_none_or(|script| script == language.script())
    })
}

pub fn launch_localization(saved: &str, preferred_tags: &[&str]) -> Arc<Localizer> {
    Localizer::shared(resolve_launch_language(crate::Settings::language_preference(saved), preferred_tags))
}

#[derive(Clone, Debug, Serialize)]
pub struct BootstrapView {
    pub launch_caption_delay_ms: u64,
    pub launch_reveal_ms: u64,
    pub launch_mark_size: f32,
    pub launch_mark_max_fraction: f32,
    pub launch_caption_gap: f32,
    pub launch_caption: Arc<str>,
    pub launch_caption_size: f32,
    pub launch_caption_color_role: &'static str,
    pub launch_mark: Option<crate::LaunchMark>,
    pub active_tag: &'static str,
    pub app_name: &'static str,
    pub common: crate::CommonCopy,
    pub recovery: crate::RecoveryCopy,
    pub shipped_tags: Vec<&'static str>,
    pub preparing_brush: Arc<str>,
    pub preparing_canvas: Arc<str>,
    pub canvas_init_failed: Arc<str>,
    pub restart_canvas: Arc<str>,
    pub application_start_failed: Arc<str>,
    pub action_failed: Arc<str>,
    pub editor_closed: Arc<str>,
    pub cannot_open_file: Arc<str>,
    pub file_error_dialog: crate::DialogIntent,
    pub progress_dialog: crate::DialogIntent,
    pub ok: Arc<str>,
    pub drawing_workspace: Arc<str>,
    pub drawing_canvas: Arc<str>,
    pub drawing_canvas_help: Arc<str>,
    pub canvas_availability: Arc<str>,
    pub starting_canvas: Arc<str>,
    pub application_menus: Arc<str>,
    pub workspace_controls: Arc<str>,
    pub canvas_status: Arc<str>,
    pub starting_webgpu: Arc<str>,
    pub restarting_canvas: Arc<str>,
    pub canvas_recovery_failed: Arc<str>,
    pub canvas_stopped: Arc<str>,
    pub canvas_restart_failed: Arc<str>,
    pub opening_files: Arc<str>,
    pub canvas_ready: Arc<str>,
    pub preparing_document: Arc<str>,
    pub loading_filters: Arc<str>,
    pub painting_unavailable_save: Arc<str>,
    pub failure_details: Arc<str>,
    pub copy_failure_details: Arc<str>,
}

pub fn launch_bootstrap_view(l: &Localizer, icon: crate::ZenIcon) -> BootstrapView {
    BootstrapView { launch_mark: Some(icon.launch_mark()), ..bootstrap_view(l) }
}

pub fn bootstrap_view(l: &Localizer) -> BootstrapView {
    BootstrapView {
        launch_caption_delay_ms: crate::LAUNCH_CAPTION_DELAY_MS,
        launch_reveal_ms: crate::LAUNCH_REVEAL_MS,
        launch_mark_size: crate::LAUNCH_MARK_SIZE,
        launch_mark_max_fraction: crate::LAUNCH_MARK_MAX_FRACTION,
        launch_caption_gap: crate::LAUNCH_CAPTION_GAP,
        launch_caption: l.text(MessageId::COMMON_COMPILING_GPU_SHADERS),
        launch_caption_size: crate::LAUNCH_CAPTION_SIZE,
        launch_caption_color_role: crate::LAUNCH_CAPTION_COLOR_ROLE,
        launch_mark: None,
        active_tag: l.language().tag(),
        app_name: l.language().app_name(),
        common: crate::CommonCopy::new(l),
        recovery: crate::RecoveryCopy::new(l),
        shipped_tags: SHIPPED_LANGUAGES.iter().map(|language| language.tag()).collect(),
        preparing_brush: l.text(MessageId::COMMON_PREPARING_BRUSH),
        preparing_canvas: l.text(MessageId::COMMON_PREPARING_CANVAS),
        canvas_init_failed: l.text(MessageId::COMMON_CANVAS_INIT_FAILED),
        restart_canvas: l.text(MessageId::COMMON_RESTART_CANVAS),
        application_start_failed: l.text(MessageId::COMMON_APPLICATION_START_FAILED),
        action_failed: l.text(MessageId::COMMON_ACTION_FAILED),
        editor_closed: l.text(MessageId::COMMON_EDITOR_CLOSED),
        cannot_open_file: l.text(MessageId::COMMON_CANNOT_OPEN_FILE),
        file_error_dialog: crate::DialogIntent::alert(),
        progress_dialog: crate::DialogIntent::progress(),
        ok: l.text(MessageId::COMMON_OK),
        drawing_workspace: l.text(MessageId::COMMON_DRAWING_WORKSPACE),
        drawing_canvas: l.text(MessageId::COMMON_DRAWING_CANVAS),
        drawing_canvas_help: l.text(MessageId::COMMON_DRAWING_CANVAS_HELP),
        canvas_availability: l.text(MessageId::COMMON_CANVAS_AVAILABILITY),
        starting_canvas: l.text(MessageId::COMMON_STARTING_CANVAS),
        application_menus: l.text(MessageId::COMMON_APPLICATION_MENUS),
        workspace_controls: l.text(MessageId::COMMON_WORKSPACE_CONTROLS),
        canvas_status: l.text(MessageId::COMMON_CANVAS_STATUS),
        starting_webgpu: l.text(MessageId::COMMON_STARTING_WEBGPU),
        restarting_canvas: l.text(MessageId::COMMON_RESTARTING_CANVAS),
        canvas_recovery_failed: l.text(MessageId::COMMON_CANVAS_RECOVERY_FAILED),
        canvas_stopped: l.text(MessageId::COMMON_CANVAS_STOPPED),
        canvas_restart_failed: l.text(MessageId::COMMON_CANVAS_RESTART_FAILED),
        opening_files: l.text(MessageId::COMMON_OPENING_FILES),
        canvas_ready: l.text(MessageId::COMMON_CANVAS_READY),
        preparing_document: l.text(MessageId::COMMON_PREPARING_DOCUMENT),
        loading_filters: l.text(MessageId::COMMON_LOADING_FILTERS),
        painting_unavailable_save: l.text(MessageId::COMMON_PAINTING_UNAVAILABLE_SAVE),
        failure_details: l.text(MessageId::COMMON_FAILURE_DETAILS),
        copy_failure_details: l.text(MessageId::COMMON_COPY_FAILURE_DETAILS),
    }
}

pub fn file_open_failure(l: &Localizer, name: &str) -> String {
    let mut args = FluentArgs::new();
    args.set("name", name);
    l.format(MessageId::COMMON_OPEN_FILE_FAILED, &args)
}

pub fn gpu_unsupported(l: &Localizer, cause: &str) -> String {
    format!("{}\n\n{cause}", l.text(MessageId::COMMON_GPU_UNSUPPORTED))
}

pub fn x11_unsupported(l: &Localizer) -> [Arc<str>; 2] {
    [MessageId::COMMON_X11_UNSUPPORTED_TITLE, MessageId::COMMON_X11_UNSUPPORTED_BODY].map(|id| l.text(id))
}

/// Immutable language context. Arguments are literal text without bidi isolation marks.
pub struct Localizer {
    language: UiLanguage,
    active: FluentBundle<FluentResource>,
    english: FluentBundle<FluentResource>,
    labels: HashMap<MessageId, Arc<str>>,
}

#[cfg(test)]
fn bundle(language: UiLanguage) -> FluentBundle<FluentResource> {
    let sources = CATALOGS.iter().find(|(tag, _)| *tag == language.tag()).unwrap().1;
    let mut bundle = FluentBundle::new_concurrent(vec![language.tag().parse().unwrap()]);
    bundle.set_use_isolating(false);
    for (domain, source) in sources {
        let resource = FluentResource::try_new((*source).to_owned()).unwrap_or_else(|(_, errors)| panic!("Invalid {} {domain} catalog: {errors:?}", language.tag()));
        bundle.add_resource(resource).unwrap_or_else(|errors| panic!("Duplicate {} {domain} catalog entries: {errors:?}", language.tag()));
    }
    bundle
}

fn render(bundle: &FluentBundle<FluentResource>, id: MessageId, args: Option<&FluentArgs<'_>>) -> Result<String, String> {
    let pattern = bundle.get_message(id.key()).and_then(|message| message.value()).ok_or_else(|| "missing message".to_owned())?;
    let mut errors = Vec::new();
    let text = bundle.format_pattern(pattern, args, &mut errors);
    if errors.is_empty() { Ok(text.into_owned()) } else { Err(format!("{errors:?}")) }
}

impl std::fmt::Debug for Localizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Localizer").field("language", &self.language).finish_non_exhaustive()
    }
}

impl Localizer {
    fn cache(language: UiLanguage) -> &'static OnceLock<Arc<Self>> {
        static CONTEXTS: [OnceLock<Arc<Localizer>>; UiLanguage::ALL.len()] = [const { OnceLock::new() }; UiLanguage::ALL.len()];
        &CONTEXTS[language.index()]
    }
    pub fn shared(language: UiLanguage) -> Arc<Self> {
        if language != UiLanguage::English { Self::shared(UiLanguage::English); }
        Arc::clone(Self::cache(language).get_or_init(|| Arc::new(Self::new(language))))
    }
    pub fn prepared(language: UiLanguage) -> Option<Arc<Self>> {
        Self::cache(language).get().cloned()
    }
    pub fn new(language: UiLanguage) -> Self {
        let mut preparation = LocalizerPreparation::cold(language);
        preparation.step(usize::MAX);
        preparation.localizer.unwrap()
    }
    #[cfg(test)]
    fn from_bundles(language: UiLanguage, active: FluentBundle<FluentResource>, english: FluentBundle<FluentResource>) -> Self {
        let mut localizer = Self { language, active, english, labels: HashMap::new() };
        for &id in MessageId::STATIC {
            match render(&localizer.active, id, None) {
                Ok(text) => { localizer.labels.insert(id, Arc::from(text)); }
                Err(error) => {
                    if let Ok(text) = render(&localizer.english, id, None) {
                        eprintln!("Localization {} {}: {error}", language.tag(), id.key());
                        localizer.labels.insert(id, Arc::from(text));
                    }
                }
            }
        }
        localizer
    }
    pub const fn language(&self) -> UiLanguage { self.language }
    /// Returns a warmed parameterless label; argument-bearing messages use `format`.
    pub fn text(&self, id: MessageId) -> Arc<str> {
        self.labels.get(&id).cloned().unwrap_or_else(|| {
            if cfg!(debug_assertions) { panic!("Message {} requires named arguments", id.key()); }
            Arc::clone(self.labels.get(&MessageId::COMMON_ERROR).expect("Generic failure label must be cached"))
        })
    }
    pub fn static_message(&self, key: &str) -> Option<MessageId> {
        self.labels.get_key_value(key).map(|(&id, _)| id)
    }
    pub fn format(&self, id: MessageId, args: &FluentArgs<'_>) -> String {
        match render(&self.active, id, Some(args)) {
            Ok(text) => text,
            Err(error) => {
                eprintln!("Localization {} {}: {error}", self.language.tag(), id.key());
                match render(&self.english, id, Some(args)) {
                    Ok(text) => text,
                    Err(error) => {
                        eprintln!("Localization en {}: {error}", id.key());
                        if cfg!(debug_assertions) { panic!("English localization failure for {}: {error}", id.key()); }
                        render(&self.active, MessageId::COMMON_ERROR, None).or_else(|_| render(&self.english, MessageId::COMMON_ERROR, None)).expect("Generic failure message must format")
                    }
                }
            }
        }
    }
}

pub struct LocalizerPreparation {
    canonical: Option<Box<LocalizerPreparation>>,
    localizer: Option<Localizer>,
    prepared: Option<Arc<Localizer>>,
    catalog: usize,
    label: usize,
}

impl LocalizerPreparation {
    pub fn new(language: UiLanguage) -> Self {
        let mut preparation = match Localizer::prepared(language) {
            Some(prepared) => Self { canonical: None, localizer: None, prepared: Some(prepared), catalog: 0, label: 0 },
            None => Self::cold(language),
        };
        if language != UiLanguage::English && Localizer::prepared(UiLanguage::English).is_none() {
            preparation.canonical = Some(Box::new(Self::cold(UiLanguage::English)));
        }
        preparation
    }
    fn cold(language: UiLanguage) -> Self {
        let mut active = FluentBundle::new_concurrent(vec![language.tag().parse().unwrap()]);
        let mut english = FluentBundle::new_concurrent(vec!["en".parse().unwrap()]);
        active.set_use_isolating(false);
        english.set_use_isolating(false);
        let localizer = Some(Localizer { language, active, english, labels: HashMap::new() });
        Self { canonical: None, localizer, prepared: None, catalog: 0, label: 0 }
    }
    pub fn step(&mut self, budget: usize) -> bool {
        if let Some(canonical) = &mut self.canonical {
            if !canonical.step(budget) { return false; }
            self.canonical.take().unwrap().finish().unwrap();
            return self.prepared.is_some();
        }
        if self.prepared.is_some() { return true; }
        let l = self.localizer.as_mut().unwrap();
        let active = CATALOG_CHUNKS.iter().find(|(tag, _)| *tag == l.language.tag()).unwrap().1;
        let english = CATALOG_CHUNKS.iter().find(|(tag, _)| *tag == "en").unwrap().1;
        for _ in 0..budget {
            if self.catalog < active.len() + english.len() {
                let (target, (domain, source)) = if self.catalog < active.len() {
                    (&mut l.active, active[self.catalog])
                } else { (&mut l.english, english[self.catalog - active.len()]) };
                let resource = FluentResource::try_new(source.to_owned())
                    .unwrap_or_else(|(_, errors)| panic!("Invalid {domain} catalog: {errors:?}"));
                target.add_resource(resource).unwrap_or_else(|errors| panic!("Duplicate {domain} catalog entries: {errors:?}"));
                self.catalog += 1;
            } else if let Some(&id) = MessageId::STATIC.get(self.label) {
                let text = render(&l.active, id, None).unwrap_or_else(|error| {
                    eprintln!("Localization {} {}: {error}", l.language.tag(), id.key());
                    render(&l.english, id, None).expect("English static message must format")
                });
                l.labels.insert(id, Arc::from(text));
                self.label += 1;
            } else { return true; }
        }
        self.catalog == active.len() + english.len() && self.label == MessageId::STATIC.len()
    }
    pub fn finish(self) -> Option<Arc<Localizer>> {
        if self.canonical.is_some() { return None; }
        if self.prepared.is_some() { return self.prepared; }
        let l = self.localizer?;
        if self.label != MessageId::STATIC.len() { return None; }
        Some(Arc::clone(Localizer::cache(l.language).get_or_init(|| Arc::new(l))))
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LanguageRequest {
    pub generation: u64,
    pub language: UiLanguage,
}

pub struct LanguageTransition {
    active: Arc<Localizer>,
    generation: u64,
    next_generation: u64,
    requested: Option<LanguageRequest>,
    prepared: Option<Arc<Localizer>>,
}

impl LanguageTransition {
    pub fn new(active: Arc<Localizer>) -> Self {
        Self { active, generation: 0, next_generation: 0, requested: None, prepared: None }
    }
    pub fn request(&mut self, preference: LanguagePreference, tags: &[&str]) -> Option<LanguageRequest> {
        let language = resolve_launch_language(preference, tags);
        if self.requested.is_some_and(|request| request.language == language) { return None; }
        self.requested = None;
        self.prepared = None;
        if self.active.language() == language { return None; }
        self.next_generation += 1;
        let request = LanguageRequest { generation: self.next_generation, language };
        self.requested = Some(request);
        Some(request)
    }
    pub fn prepared(&mut self, request: LanguageRequest, localization: Arc<Localizer>) -> bool {
        if self.requested != Some(request) || request.language != localization.language() { return false; }
        self.prepared = Some(localization);
        true
    }
    pub fn publish(&mut self, input_busy: bool) -> Option<Arc<Localizer>> {
        if input_busy { return None; }
        let localization = self.prepared.take()?;
        self.generation = self.requested.take().unwrap().generation;
        self.active = localization.clone();
        Some(localization)
    }
    pub fn generation(&self) -> u64 { self.generation }
    pub fn pending(&self) -> bool { self.requested.is_some() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_transition_coalesces_requests_and_waits_for_input() {
        let en = Localizer::shared(UiLanguage::English);
        let ja = Localizer::shared(UiLanguage::Japanese);
        let ko = Localizer::shared(UiLanguage::Korean);
        let mut transition = LanguageTransition::new(en.clone());
        assert!(transition.request(LanguagePreference::System, &["en-US"]).is_none());
        let first = transition.request(LanguagePreference::Explicit(UiLanguage::Japanese), &[]).unwrap();
        assert!(transition.request(LanguagePreference::Explicit(UiLanguage::Japanese), &[]).is_none());
        let latest = transition.request(LanguagePreference::System, &["ar", "ko-KR"]).unwrap();
        assert!(!transition.prepared(first, ja.clone()));
        assert!(!transition.prepared(latest, ja.clone()));
        assert!(transition.prepared(latest, ko.clone()));
        assert!(transition.publish(true).is_none());
        assert_eq!(transition.generation(), 0);
        assert!(transition.pending());
        assert!(Arc::ptr_eq(&transition.publish(false).unwrap(), &ko));
        assert_eq!(transition.generation(), latest.generation);
        let canceled = transition.request(LanguagePreference::System, &["ja"]).unwrap();
        assert!(transition.request(LanguagePreference::System, &["ko"]).is_none());
        assert!(!transition.prepared(canceled, ja));
        assert!(!transition.pending());
        assert!(transition.publish(false).is_none());
        let back = transition.request(LanguagePreference::System, &["unsupported"]).unwrap();
        assert!(transition.prepared(back, en.clone()));
        assert!(Arc::ptr_eq(&transition.publish(false).unwrap(), &en));
        assert!(transition.generation() > latest.generation);
    }

    #[test]
    fn incremental_language_preparation_matches_every_static_label() {
        for language in UiLanguage::ALL {
            let mut preparation = LocalizerPreparation::cold(language);
            assert!(!preparation.step(0));
            let mut quanta = 0;
            while !preparation.step(1) { quanta += 1; }
            let chunks = |tag| CATALOG_CHUNKS.iter().find(|(language, _)| *language == tag).unwrap().1.len();
            assert_eq!(quanta + 1, chunks(language.tag()) + chunks("en") + MessageId::STATIC.len());
            let complete = preparation.localizer.as_ref().unwrap();
            let baseline = Localizer::from_bundles(language, bundle(language), bundle(UiLanguage::English));
            for &id in MessageId::STATIC { assert_eq!(complete.text(id), baseline.text(id), "{} {}", language.tag(), id.key()); }
            let prepared = preparation.finish().unwrap();
            let mut warm = LocalizerPreparation::new(language);
            assert!(warm.step(0));
            assert!(Arc::ptr_eq(&prepared, &warm.finish().unwrap()));
        }
        let mut canceled = LocalizerPreparation::cold(UiLanguage::English);
        assert!(!canceled.step(1));
        assert!(canceled.finish().is_none());
    }

    #[test]
    fn preparation_chunks_preserve_all_message_values_and_attributes() {
        use crate::localization_inventory::{inventory, requirements};
        use std::collections::BTreeSet;
        fn formatted(bundle: &FluentBundle<FluentResource>, key: &str, args: &FluentArgs<'_>) -> String {
            let (id, attribute) = key.split_once('.').map_or((key, None), |(id, attribute)| (id, Some(attribute)));
            let message = bundle.get_message(id).unwrap();
            let pattern = attribute.map(|attribute| message.get_attribute(attribute).unwrap().value()).or_else(|| message.value()).unwrap();
            let mut errors = Vec::new();
            let text = bundle.format_pattern(pattern, Some(args), &mut errors).into_owned();
            assert!(errors.is_empty(), "{key}: {errors:?}");
            text
        }
        for language in UiLanguage::ALL {
            let sources = CATALOGS.iter().find(|(tag, _)| *tag == language.tag()).unwrap().1;
            let chunks = CATALOG_CHUNKS.iter().find(|(tag, _)| *tag == language.tag()).unwrap().1;
            assert!(chunks.len() > sources.len());
            for (_, source) in chunks {
                assert!(source.len() <= 4096);
                assert!(fluent_syntax::parser::parse(*source).unwrap().body.len() <= 32);
            }
            let patterns = inventory(sources).unwrap();
            assert_eq!(inventory(chunks).unwrap(), patterns, "{}", language.tag());
            let mut preparation = LocalizerPreparation::cold(language);
            while !preparation.step(1) {}
            let complete = &preparation.localizer.as_ref().unwrap().active;
            let baseline = bundle(language);
            for key in patterns.keys().filter(|key| !key.starts_with('-')) {
                let variables = requirements(key, &patterns, &mut BTreeSet::new()).unwrap();
                for count in [0, 1, 2, 5, 11, 21, 22, 37] {
                    let mut args = FluentArgs::new();
                    for variable in &variables { args.set(variable, "作品🎨{draft}\" 한글 日本語"); }
                    args.set("count", count);
                    assert_eq!(formatted(complete, key, &args), formatted(&baseline, key, &args), "{} {key}", language.tag());
                    for variable in &variables { args.set(variable, count); }
                    assert_eq!(formatted(complete, key, &args), formatted(&baseline, key, &args), "{} {key}", language.tag());
                }
            }
        }
    }

    #[test]
    fn incremental_language_preparation_warms_canonical_search_copy() {
        let mut preparation = LocalizerPreparation::cold(UiLanguage::Japanese);
        preparation.canonical = Some(Box::new(LocalizerPreparation::cold(UiLanguage::English)));
        while preparation.canonical.is_some() {
            assert!(!preparation.step(32));
            assert_eq!(preparation.label, 0);
        }
        assert!(Localizer::prepared(UiLanguage::English).is_some());
        while !preparation.step(32) {}
        assert_eq!(preparation.finish().unwrap().language(), UiLanguage::Japanese);
    }

    #[test]
    fn localized_application_names_reach_catalog_bootstrap_and_copy() {
        use UiLanguage::*;
        for language in UiLanguage::ALL {
            let expected = match language {
                Japanese => "カピカン", SimplifiedChinese => "水豚画布", TraditionalChinese => "水豚畫布",
                Korean => "카피 캔버스", Russian => "Капи Канвас", Thai => "คาปิ แคนวาส", _ => "Capy Canvas",
            };
            let l = Localizer::shared(language);
            assert_eq!(language.app_name(), expected);
            assert_eq!(crate::ui_catalog_localized(&l).app_name, expected);
            assert_eq!(bootstrap_view(&l).app_name, expected);
            assert_eq!(&*l.text(MessageId::COMMON_APP_NAME), expected);
            for id in [MessageId::COMMAND_ABOUT, MessageId::DOCUMENTS_CAPY, MessageId::COMMON_APPLICATION_START_FAILED,
                MessageId::SETTINGS_KEYMAP_INVALID, MessageId::WORKSPACE_TOOL_DESCRIPTION_WEBSITE] {
                assert!(l.text(id).contains(expected), "{}: {}", language.tag(), id.key());
            }
        }
    }

    #[test]
    fn bootstrap_copy_uses_warmed_text_and_literal_file_names() {
        let localization = launch_localization("", &["en-US"]);
        let first = bootstrap_view(&localization);
        let second = bootstrap_view(&localization);
        assert_eq!(serde_json::to_value(&first).unwrap()["launch_caption_delay_ms"], 5000);
        assert_eq!(serde_json::to_value(&first).unwrap()["launch_reveal_ms"], 500);
        assert_eq!(first.launch_mark_size, 7. * crate::layout::TILE_SIZE);
        assert_eq!(crate::launch_mark_size([1300., 900.]), first.launch_mark_size);
        assert_eq!(crate::launch_mark_size([400., 300.]), 120.);
        assert_eq!(crate::launch_mark_size([844., 390.]), 156.);
        assert_eq!(crate::launch_mark_size([0., 390.]), 0.);
        assert!(Arc::ptr_eq(&first.launch_caption, &second.launch_caption));
        assert_eq!(&*first.launch_caption, "Compiling GPU shaders…");
        assert_eq!(first.launch_caption_size, crate::UI_TEXT_PT as f32 * 96. / 72.);
        assert_eq!(first.launch_caption_gap, 18.);
        assert_eq!(first.launch_caption_color_role, "settings_secondary");
        assert!(first.launch_mark.is_none());
        for (icon, _) in crate::ZenIcon::CHOICES {
            let mark = launch_bootstrap_view(&localization, icon).launch_mark.unwrap();
            assert_eq!(mark, icon.launch_mark());
            assert_eq!(mark.icon, icon.icon());
            assert!(0.5 < mark.ink_bottom && mark.ink_bottom < 1.);
        }
        assert_eq!(serde_json::to_value(launch_bootstrap_view(&localization, crate::ZenIcon::Bathing)).unwrap()["launch_mark"]["icon"], "zen-bathing");
        assert_eq!(first.active_tag, "en");
        assert_eq!(first.shipped_tags, SHIPPED_LANGUAGES.iter().map(|language| language.tag()).collect::<Vec<_>>());
        let name = "作品{draft}\"🎨\u{2068}literal\u{2069}";
        assert_eq!(file_open_failure(&localization, name), format!("Could not open “{name}”."));
    }

    #[test]
    fn ordered_language_preferences_and_explicit_scripts() {
        use UiLanguage::*;
        for (tag, expected) in [("ja-JP", Japanese), ("ko-KR", Korean), ("zh-CN", SimplifiedChinese), ("zh-SG", SimplifiedChinese), ("zh-TW", TraditionalChinese), ("zh-HK", TraditionalChinese), ("zh-Hant-CN", TraditionalChinese), ("zh-Hans-TW", SimplifiedChinese), ("zh", SimplifiedChinese), ("ja_JP.UTF-8", Japanese), ("zh_TW.UTF-8@hans", SimplifiedChinese)] {
            assert_eq!(resolve_language(LanguagePreference::System, &[tag]), expected, "{tag}");
        }
        assert_eq!(resolve_language(LanguagePreference::System, &["ar", "zh-Latn", "ko", "ja"]), Korean);
        assert_eq!(resolve_language(LanguagePreference::System, &["en-Cyrl", "ja"]), Japanese);
        assert_eq!(resolve_language(LanguagePreference::System, &["ar", "invalid!"]), English);
        assert_eq!(resolve_language(LanguagePreference::Explicit(Japanese), &["ko"]), Japanese);
        assert_eq!(resolve_language(LanguagePreference::System, &["en", "ja"]), English);
        for tag in ["C", "POSIX", "C.UTF-8"] {
            assert_eq!(resolve_language(LanguagePreference::System, &[tag, "ja"]), English);
        }
    }

    #[test]
    fn language_regions_and_normalized_platform_spellings_use_shared_catalogs() {
        use UiLanguage::*;
        for (tag, expected) in [
            ("es-ES", Spanish), ("es-MX", Spanish), ("es-AR", Spanish),
            ("pt", BrazilianPortuguese), ("pt-BR", BrazilianPortuguese), ("pt-PT", BrazilianPortuguese),
            ("fr-CA", French), ("de-AT", German), ("id-ID", Indonesian), ("ru-RU", Russian),
            ("th-TH", Thai), ("vi-VN", Vietnamese), ("tr-TR", Turkish), ("it-IT", Italian),
            ("ES_mx.UTF-8", Spanish), ("pt_PT.utf8@latin", BrazilianPortuguese),
            ("fr_ca.UTF-8", French), ("de_AT.UTF-8@Latn", German), ("ru_RU.UTF-8@cyrillic", Russian),
            ("th_Thai_TH.UTF-8", Thai), ("VI_latn_vn", Vietnamese), ("tr_TR.utf8", Turkish),
            ("zh-TW.UTF-8@hans", SimplifiedChinese), ("zh_Hans_CN.UTF-8@hant", TraditionalChinese),
        ] {
            assert_eq!(resolve_language(LanguagePreference::System, &[tag]), expected, "{tag}");
            assert_eq!(resolve_available_language(LanguagePreference::System, &[tag], &UiLanguage::ALL), expected, "{tag}");
        }
        for tag in ["es-Cyrl", "pt-Cyrl", "fr-Cyrl", "de-Cyrl", "id-Arab", "ru-Latn", "th-Latn", "vi-Cyrl", "tr-Arab", "it-Cyrl"] {
            assert_eq!(resolve_language(LanguagePreference::System, &[tag, "ja"]), Japanese, "{tag}");
        }
        assert_eq!(normalize_language_tag(" VI_latn_vn.UTF-8 "), "vi-Latn-VN");
        assert_eq!(normalize_language_tag("ru_RU.UTF-8@cyrillic"), "ru-Cyrl-RU");
        assert_eq!(resolve_language(LanguagePreference::System, &["invalid!", "de-AT", "fr-CA"]), German);
    }

    #[test]
    fn launch_negotiation_never_selects_an_unshipped_catalog() {
        for language in UiLanguage::ALL {
            let expected = if SHIPPED_LANGUAGES.contains(&language) { language } else { UiLanguage::Japanese };
            assert_eq!(resolve_launch_language(LanguagePreference::Explicit(language), &["ja"]), expected);
            let expected = if SHIPPED_LANGUAGES.contains(&language) { language } else { UiLanguage::English };
            assert_eq!(resolve_launch_language(LanguagePreference::System, &[language.tag()]), expected);
        }
        assert_eq!(resolve_available_language(LanguagePreference::System, &["fr", "ko", "ja"], &[UiLanguage::English, UiLanguage::Japanese]), UiLanguage::Japanese);
        assert_eq!(resolve_available_language(LanguagePreference::Explicit(UiLanguage::Korean), &["fr", "ja"], &[UiLanguage::English, UiLanguage::Japanese]), UiLanguage::Japanese);
        assert_eq!(resolve_available_language(LanguagePreference::System, &["en-Cyrl", "zh-Latn", "zh-Hant"], &[UiLanguage::English, UiLanguage::TraditionalChinese]), UiLanguage::TraditionalChinese);
        assert_eq!(resolve_available_language(LanguagePreference::System, &["C", "ja"], &[UiLanguage::English, UiLanguage::Japanese]), UiLanguage::English);
    }

    #[test]
    fn language_tags_round_trip() {
        for language in UiLanguage::ALL {
            let json = serde_json::to_string(&language).unwrap();
            assert_eq!(json, format!("{:?}", language.tag()));
            assert_eq!(serde_json::from_str::<UiLanguage>(&json).unwrap(), language);
        }
        assert_eq!(LanguagePreference::default(), LanguagePreference::System);
    }

    #[test]
    fn labels_and_contexts_are_cached_and_thread_safe() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Localizer>();
        let ja = Localizer::shared(UiLanguage::Japanese);
        assert!(Arc::ptr_eq(&ja, &Localizer::shared(UiLanguage::Japanese)));
        assert!(Arc::ptr_eq(&ja.text(MessageId::COMMON_CANCEL), &ja.text(MessageId::COMMON_CANCEL)));
        let ko = Localizer::shared(UiLanguage::Korean);
        let worker = std::thread::spawn(move || ko.text(MessageId::COMMON_CANCEL));
        assert_eq!(&*ja.text(MessageId::COMMON_CANCEL), "キャンセル");
        assert_eq!(&*worker.join().unwrap(), "취소");
    }

    fn fixture(source: &str) -> FluentBundle<FluentResource> {
        let mut bundle = FluentBundle::new_concurrent(vec!["en".parse().unwrap()]);
        bundle.set_use_isolating(false);
        bundle.add_resource(FluentResource::try_new(source.to_owned()).unwrap()).unwrap();
        bundle
    }

    #[test]
    fn numeric_edits_use_the_active_context_and_keep_refused_state() {
        let english = "tool-control-selection-brush-hardness = Hardness\ntool-control-selection-brush-opacity = Opacity\nnumeric-range = { $label } is out of range.\ntool-control-selection-brush-size = Size\nnumeric-whole-pixels = { $label } needs whole pixels.\ntool-control-gap-closing = Close gaps\n";
        let japanese = "tool-control-selection-brush-hardness = 硬さ\ntool-control-selection-brush-opacity = 不透明度\nnumeric-range = { $label } は範囲外です。\ntool-control-selection-brush-size = サイズ１２\nnumeric-whole-pixels = { $label } は整数のピクセルで指定してください。\ntool-control-gap-closing = 隙間１２\n";
        let active = Localizer::from_bundles(UiLanguage::Japanese, fixture(japanese), fixture(english));
        let canonical = Localizer::from_bundles(UiLanguage::English, fixture(english), fixture(english));
        let mut capture = crate::EditingState::default();
        capture.selection.brush = serde_json::from_value(serde_json::json!({"size": 0.})).unwrap();
        let before_capture = capture.clone();
        let structural = capture.validate().unwrap_err();
        let admission = capture.clone().validate().unwrap_err();
        assert_eq!(structural, admission);
        assert_eq!(admission.message(&active), "サイズ１２ は範囲外です。");
        assert_eq!(admission.message(&canonical), "Size is out of range.");
        assert_eq!(capture, before_capture);
        let mut brush = crate::SelectionBrushOptions::default();
        let before = brush.clone();
        assert_eq!(brush.edit("selection_brush_size", 0., &active).unwrap_err(), "サイズ１２ は範囲外です。");
        assert_eq!(brush, before);
        assert_eq!(brush.edit("selection_brush_size", 0., &canonical).unwrap_err(), "Size is out of range.");
        brush.edit("selection_brush_size", 48., &active).unwrap();
        assert_eq!(brush.controls(&active, false).iter().find(|control| control.id == "selection_brush_size").unwrap().value, 48.);
    }

    #[test]
    fn translated_argument_omission_does_not_change_static_resource_eligibility() {
        let english = "common-error = Error\nresources-animated-tooltip = { $name }\n";
        let translated = "common-error = 問題\nresources-animated-tooltip = 固定の説明\n";
        for (language, active) in [(UiLanguage::English, english), (UiLanguage::Japanese, translated)] {
            let localizer = Localizer::from_bundles(language, fixture(active), fixture(english));
            assert!(localizer.static_message(MessageId::RESOURCES_ANIMATED_TOOLTIP.key()).is_none());
            assert_eq!(localizer.static_message(MessageId::COMMON_ERROR.key()), Some(MessageId::COMMON_ERROR));
            let mut args = FluentArgs::new(); args.set("name", "日本語 {literal}");
            assert_eq!(localizer.format(MessageId::RESOURCES_ANIMATED_TOOLTIP, &args), if language == UiLanguage::English { "日本語 {literal}" } else { "固定の説明" });
        }
    }

    #[test]
    fn missing_and_broken_translation_retry_english() {
        let mut localizer = Localizer::new(UiLanguage::Japanese);
        localizer.active = fixture("common-error = 問題\n");
        assert_eq!(localizer.format(MessageId::COMMON_SAVE, &FluentArgs::new()), "Save");
        localizer.active = fixture("common-save = { $missing }\ncommon-error = 問題\n");
        assert_eq!(localizer.format(MessageId::COMMON_SAVE, &FluentArgs::new()), "Save");
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "requires named arguments")]
    fn argument_bearing_messages_cannot_format_through_text() {
        let mut localizer = Localizer::new(UiLanguage::English);
        localizer.active = fixture("common-save = Save { $name }\n");
        localizer.labels.remove(&MessageId::COMMON_SAVE);
        localizer.text(MessageId::COMMON_SAVE);
    }

    #[test]
    fn named_user_arguments_remain_literal() {
        let bundle = fixture("common-save = Save { $name }\n");
        for name in ["日本語 한글 繁體 😀", "a{b} \"quoted\".capy", "\u{2068}user\u{2069}", "İı Tiếng Việt Tiếng Việt ไทย"] {
            let mut args = FluentArgs::new();
            args.set("name", name);
            assert_eq!(render(&bundle, MessageId::COMMON_SAVE, Some(&args)).unwrap(), format!("Save {name}"));
        }
    }
}
