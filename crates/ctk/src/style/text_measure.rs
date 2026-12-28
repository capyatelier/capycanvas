use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, mpsc};

pub use ctk_scene::TextMeasureCache;
use ctk_scene::{FontFamilyKind, Size, TextMeasureRequest, TextMeasurer, TextStyle};
pub use parley::fontique::{Blob, GenericFamily, Script};
use parley::fontique::{
    Collection, CollectionOptions, FallbackKey, FamilyId, FamilyInfo, FontInfo, SourceCache,
    SourceId, SourceKind,
};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, FontFeature,
    FontFeatures, FontWeight, Language, Layout, LayoutContext, LineHeight, StyleProperty,
};

static TABULAR_NUMS_FEATURE: LazyLock<[FontFeature; 1]> = LazyLock::new(|| {
    [FontFeature::parse_css_list("'tnum' 1").next().unwrap().unwrap()]
});

static SHARED_RESIDENT_FONTS: OnceLock<Arc<ResidentFontStore>> = OnceLock::new();

const MAX_FACES_PER_FAMILY: usize = 24;
const MAX_MISSING_PER_MEASURE: usize = 8;
const MAX_LOCAL_REQUESTED_CAP: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FallbackQuery {
    pub ch: char,
    pub family: GenericFamily,
    pub is_emoji: bool,
}

#[derive(Clone)]
pub struct FontPackage {
    pub blobs: Vec<Blob<u8>>,
    role: FontRole,
}

#[derive(Clone, Copy)]
enum FontRole {
    Generic(GenericFamily),
    Script(Script),
    Fallback(Option<char>),
    Named,
    BundledSans(&'static str),
}

impl FontPackage {
    pub fn generic(family: GenericFamily, blobs: Vec<Blob<u8>>) -> Self {
        Self { blobs, role: FontRole::Generic(family) }
    }

    pub fn fallback(blobs: Vec<Blob<u8>>) -> Self {
        Self { blobs, role: FontRole::Fallback(None) }
    }

    pub fn named(blobs: Vec<Blob<u8>>) -> Self {
        Self { blobs, role: FontRole::Named }
    }

    pub fn script_fallback(script: Script, blobs: Vec<Blob<u8>>) -> Self {
        Self { blobs, role: FontRole::Script(script) }
    }

    fn for_letter(self, letter: char) -> Self {
        match self.role {
            FontRole::Fallback(_) => Self { role: FontRole::Fallback(Some(letter)), ..self },
            _ => self,
        }
    }
}

pub trait FontSource: Send + 'static {
    fn load_initial(&mut self) -> Vec<FontPackage>;
    fn load_fallback(&mut self, query: FallbackQuery) -> Option<FontPackage>;
}

pub type FontChangeCallback = Arc<dyn Fn(u64) + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FontSyncOutcome {
    pub changed: bool,
    pub primary_changed: bool,
    pub epoch: u64,
    pub primary_epoch: u64,
}

enum WorkerMsg {
    PreloadInitial,
    Fallback(FallbackQuery),
}

struct SystemFontSource {
    font_cx: Option<FontContext>,
    layout_cx: LayoutContext<()>,
    loaded_sources: HashMap<SourceId, Blob<u8>>,
    loaded_blob_ids: HashMap<u64, Blob<u8>>,
}

impl SystemFontSource {
    fn new() -> Self {
        Self {
            font_cx: None,
            layout_cx: LayoutContext::new(),
            loaded_sources: HashMap::new(),
            loaded_blob_ids: HashMap::new(),
        }
    }

    fn read_font_info(&mut self, font_info: &FontInfo) -> Option<Blob<u8>> {
        let source = font_info.source();
        if let Some(blob) = self.loaded_sources.get(&source.id()) {
            return Some(blob.clone());
        }
        let blob = match source.kind() {
            SourceKind::Memory(mem) => mem.clone(),
            SourceKind::Path(path) => {
                let bytes = std::fs::read(path).ok()?;
                Blob::new(Arc::new(bytes))
            }
        };
        self.loaded_sources.insert(source.id(), blob.clone());
        self.loaded_blob_ids.insert(blob.id(), blob.clone());
        Some(blob)
    }

    fn resident_copy(&mut self, blob: &Blob<u8>) -> Blob<u8> {
        if let Some(existing) = self.loaded_blob_ids.get(&blob.id()) {
            return existing.clone();
        }
        let owned = Blob::new(Arc::new(blob.as_ref().to_vec()));
        self.loaded_blob_ids.insert(blob.id(), owned.clone());
        owned
    }

    fn load_family_blobs(&mut self, family: &FamilyInfo) -> Vec<Blob<u8>> {
        let mut blobs = Vec::new();
        let mut seen = HashSet::new();
        for font_info in family.fonts().iter().take(MAX_FACES_PER_FAMILY) {
            if let Some(blob) = self.read_font_info(font_info) && seen.insert(blob.id()) {
                blobs.push(blob);
            }
        }
        blobs
    }
}

impl FontSource for SystemFontSource {
    fn load_initial(&mut self) -> Vec<FontPackage> {
        let generics = [
            GenericFamily::SansSerif,
            GenericFamily::Monospace,
            GenericFamily::Serif,
            GenericFamily::Emoji,
        ];
        let family_ids: Vec<(GenericFamily, Vec<FamilyId>)> = {
            let font_cx = self.font_cx.get_or_insert_with(FontContext::new);
            generics.into_iter().map(|g| {
                let mut ids = Vec::new();
                if g == GenericFamily::SansSerif {
                    ids.extend(font_cx.collection.generic_families(GenericFamily::SystemUi).take(4));
                }
                ids.extend(font_cx.collection.generic_families(g).take(4));
                (g, ids)
            }).collect()
        };
        if let Some((_, ids)) = family_ids.iter().find(|(g, _)| *g == GenericFamily::SansSerif)
            && let Some(font_cx) = self.font_cx.as_mut()
        {
            font_cx.collection.set_generic_families(GenericFamily::SansSerif, ids.iter().copied());
        }
        let mut packages = Vec::new();
        for (generic, ids) in family_ids {
            for id in ids {
                let Some(info) = self.font_cx.as_mut().and_then(|fcx| fcx.collection.family(id)) else {
                    continue;
                };
                let blobs = self.load_family_blobs(&info);
                if !blobs.is_empty() {
                    packages.push(FontPackage::generic(generic, blobs));
                    break;
                }
            }
        }
        packages
    }

    fn load_fallback(&mut self, query: FallbackQuery) -> Option<FontPackage> {
        let mut buf = [0u8; 4];
        let sample: &str = query.ch.encode_utf8(&mut buf);
        let families = if query.is_emoji {
            [FontFamilyName::Generic(GenericFamily::Emoji), FontFamilyName::Generic(query.family)]
        } else {
            [FontFamilyName::Generic(query.family), FontFamilyName::Generic(GenericFamily::Emoji)]
        };
        let font_cx = self.font_cx.get_or_insert_with(FontContext::new);
        let mut builder = self.layout_cx.ranged_builder(font_cx, sample, 1.0, true);
        builder.push_default(StyleProperty::FontSize(16.0));
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(families[..].into())));
        let mut layout: Layout<()> = builder.build(sample);
        layout.break_all_lines(None);
        let inked = || layout.lines().flat_map(|line| line.runs())
            .filter(|run| run.clusters().flat_map(|c| c.glyphs()).any(|g| g.id != 0));
        let matched_blob = inked().find(|run| font_maps_char(run.font(), query.ch)).or_else(|| inked().next())
            .map(|run| run.font().data.clone())?;
        let family_info = {
            let mut probe = empty_resident_collection();
            let registered = probe.register_fonts(matched_blob.clone(), None);
            let name = registered
                .first()
                .and_then(|(fid, _)| probe.family_name(*fid))
                .map(str::to_owned);
            name.and_then(|n| font_cx.collection.family_by_name(&n))
        };
        let blobs = if let Some(info) = family_info {
            let mut loaded = self.load_family_blobs(&info);
            if !blobs_cover_char(&loaded, query.ch) {
                loaded.push(self.resident_copy(&matched_blob));
            }
            loaded
        } else {
            vec![self.resident_copy(&matched_blob)]
        };
        Some(if query.is_emoji { FontPackage::generic(GenericFamily::Emoji, blobs) } else { FontPackage::fallback(blobs) })
    }
}

fn font_maps_char(font: &parley::FontData, ch: char) -> bool {
    use skrifa::MetadataProvider;
    skrifa::FontRef::from_index(font.data.as_ref(), font.index).is_ok_and(|font| font.charmap().map(ch).is_some())
}

fn font_has_colors(font: &parley::FontData) -> bool {
    use skrifa::raw::TableProvider;
    skrifa::FontRef::from_index(font.data.as_ref(), font.index)
        .is_ok_and(|font| font.colr().is_ok() || !skrifa::bitmap::BitmapStrikes::new(&font).is_empty())
}

fn empty_resident_collection() -> Collection {
    Collection::new(CollectionOptions { shared: false, system_fonts: false })
}

fn blobs_cover_char(blobs: &[Blob<u8>], ch: char) -> bool {
    if blobs.is_empty() {
        return false;
    }
    let mut probe = empty_resident_collection();
    let mut fids = Vec::new();
    for blob in blobs {
        for (fid, _) in probe.register_fonts(blob.clone(), None) {
            if !fids.contains(&fid) {
                fids.push(fid);
            }
        }
    }
    let mut cache = SourceCache::default();
    let mut query = probe.query(&mut cache);
    query.set_families(fids);
    let mut covered = false;
    query.matches_with(|font| {
        if font.charmap().and_then(|cm| cm.map(ch)).is_some_and(|g| g != 0) {
            covered = true;
            parley::fontique::QueryStatus::Stop
        } else {
            parley::fontique::QueryStatus::Continue
        }
    });
    covered
}

fn generic_slot(family: GenericFamily) -> Option<usize> {
    match family {
        GenericFamily::SansSerif => Some(0),
        GenericFamily::Monospace => Some(1),
        GenericFamily::Serif => Some(2),
        GenericFamily::Emoji => Some(3),
        _ => None,
    }
}

fn is_concrete_script(script: Script) -> bool {
    !matches!(&script.to_bytes(), b"Zyyy" | b"Zinh" | b"Zzzz")
}

fn push_unique(target: &mut Vec<FamilyId>, ids: &[FamilyId]) -> bool {
    let mut changed = false;
    for &id in ids {
        if !target.contains(&id) {
            target.push(id);
            changed = true;
        }
    }
    changed
}

struct FontFinder {
    languages: &'static [&'static str],
    letter: char,
    wake: Arc<dyn Fn() + Send + Sync>,
}

struct StoreState {
    finder: Option<FontFinder>,
    wanted: Vec<FallbackQuery>,
    collection: Collection,
    blob_families: HashMap<u64, Vec<FamilyId>>,
    primary_families: [Vec<FamilyId>; 4],
    fallback_families: Vec<FamilyId>,
    emoji_fallbacks: Vec<FamilyId>,
    script_fallbacks: HashMap<Script, Vec<FamilyId>>,
    requested_fallbacks: HashSet<FallbackQuery>,
    bundled_sans: Option<&'static str>,
    locale: Option<Language>,
}

impl StoreState {
    fn new() -> Self {
        Self {
            collection: empty_resident_collection(),
            blob_families: HashMap::new(),
            primary_families: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
            fallback_families: Vec::new(),
            emoji_fallbacks: Vec::new(),
            script_fallbacks: HashMap::new(),
            requested_fallbacks: HashSet::new(),
            bundled_sans: None,
            finder: None,
            wanted: Vec::new(),
            locale: None,
        }
    }

    fn has_fonts(&self) -> bool {
        !self.blob_families.is_empty()
    }

    fn letter_of_locale(&self) -> Option<FallbackQuery> {
        let (finder, locale) = self.finder.as_ref().zip(self.locale.as_ref())?;
        finder.languages.contains(&locale.language()).then_some(FallbackQuery { ch: finder.letter, family: GenericFamily::SansSerif, is_emoji: false })
    }

    fn has_letter(&mut self, query: FallbackQuery) -> bool {
        let families: Vec<_> = if query.is_emoji { self.emoji_fallbacks.clone() } else {
            let primary = generic_slot(query.family).map(|slot| &self.primary_families[slot]);
            primary.into_iter().flatten().chain(&self.fallback_families).chain(&self.emoji_fallbacks).copied().collect()
        };
        families.into_iter().any(|family| self.family_maps_char(family, query.ch))
    }

    fn register_blobs(&mut self, blobs: Vec<Blob<u8>>) -> (Vec<FamilyId>, bool) {
        let mut family_ids = Vec::new();
        let mut registered_new = false;
        for blob in blobs {
            let blob_id = blob.id();
            if let Some(existing) = self.blob_families.get(&blob_id) {
                push_unique(&mut family_ids, existing);
                continue;
            }
            let registered = self.collection.register_fonts(blob, None);
            let mut ids = Vec::new();
            for (fid, _) in registered {
                if !ids.contains(&fid) {
                    ids.push(fid);
                }
            }
            if !ids.is_empty() {
                registered_new = true;
                push_unique(&mut family_ids, &ids);
                self.blob_families.insert(blob_id, ids);
            }
        }
        (family_ids, registered_new)
    }

    fn apply_package(&mut self, package: FontPackage, is_primary: bool) -> (bool, bool) {
        if let FontRole::BundledSans(name) = package.role
            && self.bundled_sans.replace(name) == Some(name)
        {
            return (false, false);
        }
        if let FontRole::BundledSans(name) = package.role
            && let Some(family) = self.collection.family_by_name(name)
        {
            for face in family.fonts() {
                self.collection.unregister_font(family.id(), face.width(), face.style(), face.weight());
            }
        }
        let (family_ids, registered_new) = self.register_blobs(package.blobs);
        if family_ids.is_empty() {
            return (false, false);
        }
        if matches!(package.role, FontRole::BundledSans(_)) {
            let sans = &mut self.primary_families[0];
            sans.retain(|family| !family_ids.contains(family));
            sans.splice(..0, family_ids);
            self.rebuild_family_maps();
            return (true, true);
        }
        if matches!(package.role, FontRole::Named) {
            return (registered_new, registered_new);
        }
        let primary = match package.role {
            FontRole::Generic(family) if is_primary => generic_slot(family),
            _ => None,
        };
        let families = match (primary, package.role) {
            (Some(slot), _) => &mut self.primary_families[slot],
            (_, FontRole::Generic(GenericFamily::Emoji)) => &mut self.emoji_fallbacks,
            (_, FontRole::Script(script)) if is_concrete_script(script) => self.script_fallbacks.entry(script).or_default(),
            _ => &mut self.fallback_families,
        };
        let changed = match package.role {
            FontRole::Fallback(Some(ch)) if primary.is_none() => self.place_fallback_ahead(&family_ids, ch) || registered_new,
            _ => push_unique(families, &family_ids) || registered_new,
        };
        if changed {
            self.rebuild_family_maps();
        }
        (changed, changed && primary.is_some())
    }

    fn place_fallback_ahead(&mut self, family_ids: &[FamilyId], ch: char) -> bool {
        let before = self.fallback_families.clone();
        let kept: Vec<FamilyId> = before.iter().copied().filter(|family| !family_ids.contains(family)).collect();
        let at = kept.iter().position(|&family| !self.family_maps_char(family, ch)).unwrap_or(kept.len());
        self.fallback_families = kept[..at].iter().chain(family_ids).chain(&kept[at..]).copied().collect();
        self.fallback_families != before
    }

    fn family_maps_char(&mut self, family: FamilyId, ch: char) -> bool {
        let mut cache = SourceCache::default();
        let mut query = self.collection.query(&mut cache);
        query.set_families([parley::fontique::QueryFamily::Id(family)]);
        let mut maps = false;
        query.matches_with(|font| {
            maps = font.charmap().and_then(|charmap| charmap.map(ch)).is_some_and(|glyph| glyph != 0);
            if maps { parley::fontique::QueryStatus::Stop } else { parley::fontique::QueryStatus::Continue }
        });
        maps
    }

    fn rebuild_family_maps(&mut self) {
        for (slot, generic) in [
            (0, GenericFamily::SansSerif),
            (1, GenericFamily::Monospace),
            (2, GenericFamily::Serif),
        ] {
            let primary = &self.primary_families[slot];
            self.collection.set_generic_families(
                generic,
                primary.iter().chain(self.fallback_families.iter()).copied(),
            );
        }
        self.collection.set_generic_families(
            GenericFamily::Emoji,
            self.primary_families[3].iter().chain(self.emoji_fallbacks.iter()).copied(),
        );
        for (&script, families) in &self.script_fallbacks {
            self.collection.set_fallbacks(FallbackKey::from(script), families.iter().copied());
        }
    }
}

struct StoreShared {
    epoch: AtomicU64,
    primary_epoch: AtomicU64,
    ready: AtomicBool,
    has_fonts: AtomicBool,
    pending_jobs: AtomicUsize,
    state: Mutex<StoreState>,
    idle_cv: Condvar,
    on_change: Mutex<Option<FontChangeCallback>>,
}

impl StoreShared {
    fn new(ready: bool, pending_jobs: usize) -> Self {
        Self {
            epoch: AtomicU64::new(0),
            primary_epoch: AtomicU64::new(0),
            ready: AtomicBool::new(ready),
            has_fonts: AtomicBool::new(false),
            pending_jobs: AtomicUsize::new(pending_jobs),
            state: Mutex::new(StoreState::new()),
            idle_cv: Condvar::new(),
            on_change: Mutex::new(None),
        }
    }

    fn publish_packages(
        &self,
        packages: Vec<FontPackage>,
        treat_generic_as_primary: bool,
        mark_ready: bool,
    ) -> (bool, u64) {
        let mut changed = false;
        let mut primary_changed = false;
        let new_epoch = {
            let mut state = self.state.lock().unwrap();
            for package in packages {
                let (pkg_changed, pkg_primary) = state.apply_package(package, treat_generic_as_primary);
                changed |= pkg_changed;
                primary_changed |= pkg_primary;
            }
            if state.has_fonts() {
                self.has_fonts.store(true, Ordering::Release);
            }
            if primary_changed {
                self.primary_epoch.fetch_add(1, Ordering::AcqRel);
            }
            let epoch = if changed {
                self.epoch.fetch_add(1, Ordering::AcqRel) + 1
            } else {
                self.epoch.load(Ordering::Acquire)
            };
            if mark_ready {
                self.ready.store(true, Ordering::Release);
            }
            epoch
        };
        if changed {
            self.notify_change(new_epoch);
        }
        (changed, new_epoch)
    }

    fn renew(&self) { self.notify_change(self.epoch.fetch_add(1, Ordering::AcqRel) + 1); }

    fn notify_change(&self, epoch: u64) {
        let cb = self.on_change.lock().unwrap().clone();
        if let Some(callback) = cb {
            callback(epoch);
        }
    }

    fn finish_job(&self) {
        let _guard = self.state.lock().unwrap();
        self.pending_jobs.fetch_sub(1, Ordering::AcqRel);
        self.idle_cv.notify_all();
    }
}

fn resident_covers_query(
    shared: &StoreShared,
    layout_cx: &mut LayoutContext<()>,
    query: FallbackQuery,
) -> bool {
    if !shared.has_fonts.load(Ordering::Acquire) {
        return false;
    }
    let collection = shared.state.lock().unwrap().collection.clone();
    let mut font_cx = FontContext { collection, source_cache: SourceCache::default() };
    let mut buf = [0u8; 4];
    let sample: &str = query.ch.encode_utf8(&mut buf);
    let families = if query.is_emoji {
        [FontFamilyName::Generic(GenericFamily::Emoji), FontFamilyName::Generic(query.family)]
    } else {
        [FontFamilyName::Generic(query.family), FontFamilyName::Generic(GenericFamily::Emoji)]
    };
    let mut builder = layout_cx.ranged_builder(&mut font_cx, sample, 1.0, true);
    builder.push_default(StyleProperty::FontSize(16.0));
    builder.push_default(StyleProperty::FontFamily(FontFamily::List(families[..].into())));
    let mut layout: Layout<()> = builder.build(sample);
    layout.break_all_lines(None);
    layout
        .lines()
        .flat_map(|line| line.runs())
        .any(|run| run.clusters().flat_map(|cluster| cluster.glyphs()).any(|g| g.id != 0) && font_maps_char(run.font(), query.ch))
}

struct FontWorker {
    source: Box<dyn FontSource>,
    probe_layout_cx: LayoutContext<()>,
}

impl FontWorker {
    fn handle(&mut self, shared: &StoreShared, msg: WorkerMsg) {
        match msg {
            WorkerMsg::PreloadInitial => {
                let packages = self.source.load_initial();
                shared.publish_packages(packages, true, true);
            }
            WorkerMsg::Fallback(query) => {
                if !resident_covers_query(shared, &mut self.probe_layout_cx, query)
                    && let Some(package) = self.source.load_fallback(query)
                {
                    shared.publish_packages(vec![package.for_letter(query.ch)], false, false);
                }
            }
        }
        shared.finish_job();
    }
}

pub struct ResidentFontStore {
    shared: Arc<StoreShared>,
    loader: Option<mpsc::Sender<WorkerMsg>>,
}

impl ResidentFontStore {
    pub fn new_system() -> Arc<Self> {
        Self::with_source(SystemFontSource::new())
    }

    pub fn with_source<S: FontSource>(source: S) -> Arc<Self> {
        let shared = Arc::new(StoreShared::new(false, 1));
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(WorkerMsg::PreloadInitial);
        let worker_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new().name("ctk-font-loader".into()).spawn(move || {
            let mut worker = FontWorker { source: Box::new(source), probe_layout_cx: LayoutContext::new() };
            while let Ok(msg) = rx.recv() {
                worker.handle(&worker_shared, msg);
            }
        });
        if spawned.is_err() {
            shared.ready.store(true, Ordering::Release);
            shared.finish_job();
            return Arc::new(Self { shared, loader: None });
        }
        Arc::new(Self { shared, loader: Some(tx) })
    }

    pub fn from_packages(packages: Vec<FontPackage>) -> Arc<Self> {
        let shared = Arc::new(StoreShared::new(true, 0));
        shared.publish_packages(packages, true, true);
        Arc::new(Self { shared, loader: None })
    }

    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::Acquire)
    }

    pub fn locale(&self) -> Option<Language> { self.shared.state.lock().unwrap().locale }

    pub fn set_locale(&self, tag: &str) -> bool {
        let locale = Language::parse(tag).ok();
        let epoch = {
            let mut state = self.shared.state.lock().unwrap();
            if state.locale == locale { return false; }
            state.locale = locale;
            self.shared.epoch.fetch_add(1, Ordering::AcqRel) + 1
        };
        self.shared.notify_change(epoch);
        self.want_letter_of_locale();
        true
    }

    pub fn find_fonts(&self, languages: &'static [&'static str], letter: char, wake: Arc<dyn Fn() + Send + Sync>) {
        self.shared.state.lock().unwrap().finder = Some(FontFinder { languages, letter, wake });
        self.shared.renew();
        self.want_letter_of_locale();
    }

    pub fn wanted_letter(&self) -> Option<FallbackQuery> { self.shared.state.lock().unwrap().wanted.first().copied() }

    pub fn awaits_font(&self) -> bool {
        let state = self.shared.state.lock().unwrap();
        state.finder.is_some() && !state.wanted.is_empty()
    }

    pub fn locale_awaits_font(&self) -> bool {
        let state = self.shared.state.lock().unwrap();
        state.letter_of_locale().is_some_and(|letter| state.wanted.contains(&letter))
    }

    fn want_letter_of_locale(&self) {
        let letter = self.shared.state.lock().unwrap().letter_of_locale();
        if let Some(letter) = letter { self.want_letter(letter); }
    }

    fn want_letter(&self, query: FallbackQuery) -> bool {
        let wake = {
            let mut state = self.shared.state.lock().unwrap();
            if !state.requested_fallbacks.insert(query) || state.has_letter(query) { return false; }
            state.wanted.push(query);
            state.finder.as_ref().map(|finder| finder.wake.clone())
        };
        wake.map(|wake| wake()).is_some()
    }

    pub fn find_letters(&self, layout: &Layout<()>, text: &str, family: FontFamilyKind) -> bool {
        missing_glyphs(layout, text, generic_family(family), |query| self.request_fallback(query)) && self.awaits_font()
    }

    pub fn letters_delayed(&self, delayed: impl Fn(&FallbackQuery) -> bool) { self.shared.state.lock().unwrap().wanted.sort_by_key(delayed); }

    pub fn letters_settled(&self, settled: impl Fn(&FallbackQuery) -> bool, font: Option<FontPackage>) {
        let letters: Vec<_> = self.shared.state.lock().unwrap().wanted.extract_if(.., |query| settled(query)).collect();
        let published = font.zip(letters.first()).is_some_and(|(font, letter)| self.shared.publish_packages(vec![font.for_letter(letter.ch)], false, false).0);
        if !published { self.shared.renew(); }
    }

    pub fn primary_epoch(&self) -> u64 {
        self.shared.primary_epoch.load(Ordering::Acquire)
    }

    pub fn is_ready(&self) -> bool {
        self.shared.ready.load(Ordering::Acquire)
    }

    pub fn has_fonts(&self) -> bool {
        self.shared.has_fonts.load(Ordering::Acquire)
    }

    pub fn set_on_change(&self, callback: Option<FontChangeCallback>) {
        *self.shared.on_change.lock().unwrap() = callback;
    }

    pub fn register_resident_fonts(&self, packages: Vec<FontPackage>) -> u64 {
        self.shared.publish_packages(packages, true, false).1
    }

    pub fn request_fallback(&self, query: FallbackQuery) -> bool {
        let Some(loader) = &self.loader else { return self.want_letter(query) };
        {
            let mut state = self.shared.state.lock().unwrap();
            if !state.requested_fallbacks.insert(query) {
                return false;
            }
            self.shared.pending_jobs.fetch_add(1, Ordering::AcqRel);
        }
        if loader.send(WorkerMsg::Fallback(query)).is_err() {
            self.shared.finish_job();
            return false;
        }
        true
    }

    pub fn snapshot_font_context(&self) -> (FontContext, u64, u64) {
        let state = self.shared.state.lock().unwrap();
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        let primary_epoch = self.shared.primary_epoch.load(Ordering::Acquire);
        let font_cx = FontContext {
            collection: state.collection.clone(),
            source_cache: SourceCache::default(),
        };
        (font_cx, epoch, primary_epoch)
    }

    pub fn sync_font_context(
        &self,
        font_cx: &mut FontContext,
        synced_epoch: &mut u64,
        synced_primary_epoch: &mut u64,
    ) -> FontSyncOutcome {
        let current_epoch = self.shared.epoch.load(Ordering::Acquire);
        let current_primary = self.shared.primary_epoch.load(Ordering::Acquire);
        if current_epoch == *synced_epoch && current_primary == *synced_primary_epoch {
            return FontSyncOutcome {
                changed: false,
                primary_changed: false,
                epoch: current_epoch,
                primary_epoch: current_primary,
            };
        }
        let state = self.shared.state.lock().unwrap();
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        let primary_epoch = self.shared.primary_epoch.load(Ordering::Acquire);
        font_cx.collection = state.collection.clone();
        let changed = epoch != *synced_epoch;
        let primary_changed = primary_epoch != *synced_primary_epoch;
        *synced_epoch = epoch;
        *synced_primary_epoch = primary_epoch;
        FontSyncOutcome { changed, primary_changed, epoch, primary_epoch }
    }

    pub fn wait_until_ready(&self) {
        let mut guard = self.shared.state.lock().unwrap();
        while !self.shared.ready.load(Ordering::Acquire) {
            guard = self.shared.idle_cv.wait(guard).unwrap();
        }
    }

    pub fn wait_idle(&self) {
        let mut guard = self.shared.state.lock().unwrap();
        while !self.shared.ready.load(Ordering::Acquire)
            || self.shared.pending_jobs.load(Ordering::Acquire) > 0
        {
            guard = self.shared.idle_cv.wait(guard).unwrap();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedFonts {
    System,
    Resident,
}

pub fn init_shared_fonts(fonts: SharedFonts) -> &'static Arc<ResidentFontStore> {
    SHARED_RESIDENT_FONTS.get_or_init(|| match fonts {
        SharedFonts::System => ResidentFontStore::new_system(),
        SharedFonts::Resident => ResidentFontStore::from_packages(Vec::new()),
    })
}

pub fn shared_resident_fonts() -> &'static Arc<ResidentFontStore> {
    init_shared_fonts(SharedFonts::System)
}

pub struct BundledFontFamily {
    pub name: &'static str,
    pub faces: &'static [&'static [u8]],
    pub fallbacks: &'static [&'static [u8]],
}

impl BundledFontFamily {
    pub fn install_as_sans(&self, store: &ResidentFontStore) {
        if store.shared.state.lock().unwrap().bundled_sans == Some(self.name) { return; }
        let blobs = self.faces.iter().map(|&bytes| Blob::new(Arc::new(bytes))).collect();
        let fallbacks = self.fallbacks.iter().map(|&bytes| FontPackage::fallback(vec![Blob::new(Arc::new(bytes))]));
        store.register_resident_fonts(std::iter::once(FontPackage { blobs, role: FontRole::BundledSans(self.name) }).chain(fallbacks).collect());
    }
}

pub fn font_epoch() -> u64 {
    shared_resident_fonts().epoch()
}

pub fn set_font_change_callback(callback: Option<FontChangeCallback>) {
    shared_resident_fonts().set_on_change(callback);
}

fn generic_family(kind: FontFamilyKind) -> GenericFamily {
    match kind {
        FontFamilyKind::SansSerif | FontFamilyKind::Named(_) => GenericFamily::SansSerif,
        FontFamilyKind::Monospace => GenericFamily::Monospace,
        FontFamilyKind::Serif => GenericFamily::Serif,
    }
}

fn needs_glyph_fallback(ch: char) -> bool {
    !ch.is_control()
        && !ch.is_whitespace()
        && !matches!(ch, '\u{200B}'..='\u{200F}' | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}')
}

fn provisional_size(req: TextMeasureRequest<'_>, size: f32, fallback_h: f32) -> Size {
    let char_w = (size * 0.6).max(1.0);
    let max_lines = req.max_lines.map(|n| n as usize);
    let mut width = 0.0_f32;
    let mut lines = 0usize;
    for raw_line in req.text.split('\n') {
        let count = raw_line.chars().count();
        let line_w = count as f32 * char_w;
        if let Some(limit) = req.max_width && limit > 0.0 && line_w > limit {
            let chars_per_line = (limit / char_w).floor().max(1.0) as usize;
            let wrapped = count.div_ceil(chars_per_line).max(1);
            lines += wrapped;
            width = width.max(limit);
        } else {
            lines += 1;
            width = width.max(line_w);
        }
        if let Some(max_l) = max_lines && lines >= max_l {
            lines = max_l;
            break;
        }
    }
    Size::new(width.max(0.0), (lines.max(1) as f32 * fallback_h).max(fallback_h))
}

fn layout_size(layout: &Layout<()>, fallback_h: f32, max_lines: Option<u32>) -> Size {
    let Some(max_lines) = max_lines else {
        return Size::new(layout.width().max(0.0), layout.height().max(fallback_h));
    };
    if max_lines == 0 {
        return Size::new(0.0, 0.0);
    }
    let limit = max_lines as usize;
    if layout.len() <= limit {
        return Size::new(layout.width().max(0.0), layout.height().max(fallback_h));
    }
    let (w, h) = layout.lines().take(limit).fold((0.0_f32, 0.0_f32), |(w, h), line| {
        let m = line.metrics();
        (w.max(m.advance), h.max(m.block_max_coord))
    });
    Size::new(w.max(0.0), h.max(fallback_h))
}

pub struct ParleyTextMeasurer {
    fonts: Arc<ResidentFontStore>,
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
    synced_epoch: u64,
    synced_primary_epoch: u64,
    locale: Option<Language>,
    has_fonts: bool,
    saw_unresolved: bool,
    local_requested: HashSet<FallbackQuery>,
}

impl Default for ParleyTextMeasurer {
    fn default() -> Self {
        Self::new()
    }
}

impl ParleyTextMeasurer {
    pub fn new() -> Self {
        Self::with_fonts(Arc::clone(shared_resident_fonts()))
    }

    pub fn with_fonts(fonts: Arc<ResidentFontStore>) -> Self {
        let (font_cx, synced_epoch, synced_primary_epoch) = fonts.snapshot_font_context();
        Self {
            locale: fonts.locale(),
            has_fonts: fonts.has_fonts(),
            fonts,
            font_cx,
            layout_cx: LayoutContext::new(),
            synced_epoch,
            synced_primary_epoch,
            saw_unresolved: false,
            local_requested: HashSet::new(),
        }
    }

    pub fn fonts(&self) -> &Arc<ResidentFontStore> {
        &self.fonts
    }

    pub fn font_epoch(&self) -> u64 {
        self.synced_epoch
    }

    pub fn sync_fonts(&mut self) -> FontSyncOutcome {
        let outcome = self.fonts.sync_font_context(
            &mut self.font_cx,
            &mut self.synced_epoch,
            &mut self.synced_primary_epoch,
        );
        if outcome.changed {
            self.has_fonts = self.fonts.has_fonts();
            self.locale = self.fonts.locale();
        }
        outcome
    }

    pub fn has_unresolved(&self) -> bool {
        self.saw_unresolved
    }

    pub fn clear_unresolved(&mut self) {
        self.saw_unresolved = false;
    }

}

pub(crate) fn missing_glyphs(
    layout: &Layout<()>, text: &str, family: GenericFamily, mut request: impl FnMut(FallbackQuery) -> bool,
) -> bool {
    let mut unresolved = false;
    let mut requested = 0usize;
    for line in layout.lines() {
        for run in line.runs() {
            for cluster in run.clusters() {
                if cluster.is_space_or_nbsp() || cluster.is_hard_line_break() {
                    continue;
                }
                let Some(slice) = text.get(cluster.text_range()) else {
                    continue;
                };
                let missing = cluster.glyphs().any(|g| g.id == 0);
                let decomposed = !missing && cluster.glyphs().count() > slice.chars().count();
                let is_emoji = cluster.is_emoji();
                let colorless = is_emoji && slice.contains('\u{FE0F}') && !font_has_colors(run.font());
                if !missing && !decomposed && !colorless {
                    continue;
                }
                unresolved |= missing;
                for ch in slice.chars() {
                    if !needs_glyph_fallback(ch) || decomposed && font_maps_char(run.font(), ch) {
                        continue;
                    }
                    let query = FallbackQuery { ch, family, is_emoji };
                    if request(query) {
                        unresolved = true;
                        requested += 1;
                        if requested >= MAX_MISSING_PER_MEASURE {
                            return true;
                        }
                    }
                }
            }
        }
    }
    unresolved
}

impl TextMeasurer for ParleyTextMeasurer {
    fn measure(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        self.measure_styled(TextMeasureRequest::new(text, style).with_max_width(max_width))
    }

    fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        let size = req.style.font_size.max(1.0);
        let fallback_h = req.style.line_height.map_or(size * 1.25, |lh| size * lh.max(0.5));
        if req.text.is_empty() {
            return Size::new(0.0, fallback_h);
        }
        if req.max_lines == Some(0) {
            return Size::new(0.0, 0.0);
        }
        if !self.has_fonts {
            self.saw_unresolved = true;
            return provisional_size(req, size, fallback_h);
        }
        let generic = generic_family(req.style.family);
        let mut builder = self.layout_cx.ranged_builder(&mut self.font_cx, req.text, 1.0, true);
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::Locale(self.locale));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(req.style.font_weight)));
        req.style.family.with_fallbacks(
            FontFamilyName::Generic(generic), FontFamilyName::Generic(GenericFamily::Emoji), FontFamilyName::named,
            |stack| builder.push_default(StyleProperty::FontFamily(FontFamily::List(stack.into()))),
        );
        if req.style.wrap == ctk_scene::TextWrap::WordChar {
            builder.push_default(StyleProperty::OverflowWrap(parley::OverflowWrap::BreakWord));
        }
        if req.style.tabular_nums {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::List(
                TABULAR_NUMS_FEATURE[..].into(),
            )));
        }
        if let Some(lh) = req.style.line_height && lh > 0.0 && lh.is_finite() {
            builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(lh)));
        }
        let mut layout: Layout<()> = builder.build(req.text);
        layout.set_alignment(Alignment::Start, AlignmentOptions::default());
        layout.break_all_lines(req.max_width);
        self.saw_unresolved |= missing_glyphs(&layout, req.text, generic, |query| {
            if self.local_requested.len() >= MAX_LOCAL_REQUESTED_CAP { self.local_requested.clear(); }
            self.local_requested.insert(query) && self.fonts.request_fallback(query)
        });
        layout_size(&layout, fallback_h, req.max_lines)
    }
}

pub struct CachedTextMeasurer {
    measurer: ParleyTextMeasurer,
    cache: TextMeasureCache,
    cache_epoch: u64,
    cache_primary_epoch: u64,
}

impl Default for CachedTextMeasurer {
    fn default() -> Self {
        Self::new()
    }
}

impl CachedTextMeasurer {
    pub fn new() -> Self {
        Self::with_fonts(Arc::clone(shared_resident_fonts()))
    }

    pub fn with_fonts(fonts: Arc<ResidentFontStore>) -> Self {
        let measurer = ParleyTextMeasurer::with_fonts(fonts);
        let cache_epoch = measurer.synced_epoch;
        let cache_primary_epoch = measurer.synced_primary_epoch;
        Self { measurer, cache: TextMeasureCache::new(), cache_epoch, cache_primary_epoch }
    }

    pub fn fonts(&self) -> &Arc<ResidentFontStore> {
        self.measurer.fonts()
    }

    pub fn font_epoch(&self) -> u64 {
        self.cache_epoch
    }

    pub fn sync_fonts(&mut self) -> bool {
        let outcome = self.measurer.sync_fonts();
        let primary_changed = outcome.primary_epoch != self.cache_primary_epoch;
        let epoch_changed = outcome.epoch != self.cache_epoch;
        let invalidated = primary_changed || (epoch_changed && self.measurer.has_unresolved());
        if invalidated {
            self.cache.clear();
            self.measurer.clear_unresolved();
        }
        self.cache_epoch = outcome.epoch;
        self.cache_primary_epoch = outcome.primary_epoch;
        invalidated
    }

    pub fn measure(&mut self, req: TextMeasureRequest<'_>) -> Size {
        self.cache.measure(&mut self.measurer, req)
    }

    pub fn measure_simple(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        self.measure(TextMeasureRequest::new(text, style).with_max_width(max_width))
    }

    pub fn as_ctx(&mut self) -> BuildMeasureCtx<'_> {
        self.sync_fonts();
        BuildMeasureCtx::new(&mut self.measurer, &mut self.cache)
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }
}

pub fn with_shared_measurer<R>(f: impl FnOnce(&mut CachedTextMeasurer) -> R) -> R {
    thread_local! {
        static MEASURER: RefCell<CachedTextMeasurer> = RefCell::new(CachedTextMeasurer::new());
    }
    MEASURER.with(|cell| f(&mut cell.borrow_mut()))
}

pub struct BuildMeasureCtx<'a> {
    measurer: &'a mut dyn TextMeasurer,
    cache: &'a mut TextMeasureCache,
}

impl<'a> BuildMeasureCtx<'a> {
    pub fn new(measurer: &'a mut dyn TextMeasurer, cache: &'a mut TextMeasureCache) -> Self {
        Self { measurer, cache }
    }

    pub fn measure(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        let req = TextMeasureRequest::new(text, style).with_max_width(max_width);
        self.cache.measure(self.measurer, req)
    }

    pub fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        self.cache.measure(self.measurer, req)
    }
}

pub fn estimate_text_width(text: &str, char_width: f32) -> f32 {
    text.chars().count() as f32 * char_width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::Interaction;
    use crate::overlay::{PopupItemSpec, PopupModel};
    use crate::style::{DefaultClass, DefaultTheme, MenuCatalog, SurfaceTone};
    use ctk_scene::Rect;
    use std::thread::ThreadId;

    struct CountingMeasurer {
        calls: usize,
        advance_px: f32,
    }

    impl TextMeasurer for CountingMeasurer {
        fn measure(
            &mut self,
            text: &str,
            font_size: f32,
            _font_weight: f32,
            max_width: Option<f32>,
        ) -> Size {
            self.calls += 1;
            let raw = text.chars().count() as f32 * self.advance_px;
            Size::new(max_width.map_or(raw, |m| raw.min(m)), font_size * 1.25)
        }
    }

    fn push_u16(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_i16(out: &mut Vec<u8>, v: i16) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_be_bytes());
    }

    fn sfnt_checksum(data: &[u8]) -> u32 {
        let mut sum = 0u32;
        for chunk in data.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            sum = sum.wrapping_add(u32::from_be_bytes(word));
        }
        sum
    }

    fn build_name_table(family: &str, subfamily: &str) -> Vec<u8> {
        let mut fam_utf16 = Vec::new();
        for u in family.encode_utf16() {
            push_u16(&mut fam_utf16, u);
        }
        let mut sub_utf16 = Vec::new();
        for u in subfamily.encode_utf16() {
            push_u16(&mut sub_utf16, u);
        }
        let mut out = Vec::new();
        push_u16(&mut out, 0);
        push_u16(&mut out, 2);
        push_u16(&mut out, 30);
        for (name_id, len, off) in [
            (1u16, fam_utf16.len() as u16, 0u16),
            (2u16, sub_utf16.len() as u16, fam_utf16.len() as u16),
        ] {
            push_u16(&mut out, 3);
            push_u16(&mut out, 1);
            push_u16(&mut out, 0x0409);
            push_u16(&mut out, name_id);
            push_u16(&mut out, len);
            push_u16(&mut out, off);
        }
        out.extend_from_slice(&fam_utf16);
        out.extend_from_slice(&sub_utf16);
        out
    }

    fn build_cmap_format4(entries: &[(char, u16)]) -> Vec<u8> {
        let mut sorted: Vec<(u16, u16)> = entries.iter().map(|&(c, g)| (c as u16, g)).collect();
        sorted.sort_by_key(|&(cp, _)| cp);
        let seg_count = sorted.len() + 1;
        let seg_count_x2 = (seg_count * 2) as u16;
        let mut search_range = 2u16;
        let mut entry_selector = 0u16;
        while search_range * 2 <= seg_count_x2 {
            search_range *= 2;
            entry_selector += 1;
        }
        let range_shift = seg_count_x2 - search_range;
        let sub_len = (16 + seg_count * 8) as u16;
        let mut out = Vec::new();
        push_u16(&mut out, 0);
        push_u16(&mut out, 1);
        push_u16(&mut out, 3);
        push_u16(&mut out, 1);
        push_u32(&mut out, 12);
        push_u16(&mut out, 4);
        push_u16(&mut out, sub_len);
        push_u16(&mut out, 0);
        push_u16(&mut out, seg_count_x2);
        push_u16(&mut out, search_range);
        push_u16(&mut out, entry_selector);
        push_u16(&mut out, range_shift);
        for &(cp, _) in &sorted {
            push_u16(&mut out, cp);
        }
        push_u16(&mut out, 0xFFFF);
        push_u16(&mut out, 0);
        for &(cp, _) in &sorted {
            push_u16(&mut out, cp);
        }
        push_u16(&mut out, 0xFFFF);
        for &(cp, gid) in &sorted {
            push_i16(&mut out, (i32::from(gid) - i32::from(cp)) as i16);
        }
        push_i16(&mut out, 1);
        for _ in 0..seg_count {
            push_u16(&mut out, 0);
        }
        out
    }

    fn build_gsub_tnum(subs: &[(u16, u16)]) -> Vec<u8> {
        let mut sorted = subs.to_vec();
        sorted.sort_by_key(|&(src, _)| src);
        let n = sorted.len() as u16;
        let mut out = Vec::new();
        push_u16(&mut out, 1);
        push_u16(&mut out, 0);
        push_u16(&mut out, 10);
        push_u16(&mut out, 30);
        push_u16(&mut out, 44);
        push_u16(&mut out, 1);
        out.extend_from_slice(b"DFLT");
        push_u16(&mut out, 8);
        push_u16(&mut out, 4);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0xFFFF);
        push_u16(&mut out, 1);
        push_u16(&mut out, 0);
        push_u16(&mut out, 1);
        out.extend_from_slice(b"tnum");
        push_u16(&mut out, 8);
        push_u16(&mut out, 0);
        push_u16(&mut out, 1);
        push_u16(&mut out, 0);
        push_u16(&mut out, 1);
        push_u16(&mut out, 4);
        push_u16(&mut out, 1);
        push_u16(&mut out, 0);
        push_u16(&mut out, 1);
        push_u16(&mut out, 8);
        push_u16(&mut out, 2);
        push_u16(&mut out, 6 + 2 * n);
        push_u16(&mut out, n);
        for &(_, dst) in &sorted {
            push_u16(&mut out, dst);
        }
        push_u16(&mut out, 1);
        push_u16(&mut out, n);
        for &(src, _) in &sorted {
            push_u16(&mut out, src);
        }
        out
    }

    fn build_synthetic_ttf(
        family: &str,
        subfamily: &str,
        weight: u16,
        notdef_advance: u16,
        glyphs: &[(char, u16)],
        tnum_extra: &[(char, u16)],
    ) -> Blob<u8> {
        let mut advances = vec![notdef_advance];
        let mut cmap_entries = Vec::new();
        let mut char_to_gid = HashMap::new();
        for &(ch, adv) in glyphs {
            let gid = advances.len() as u16;
            advances.push(adv);
            cmap_entries.push((ch, gid));
            char_to_gid.insert(ch, gid);
        }
        let mut gsub_subs = Vec::new();
        for &(ch, tnum_adv) in tnum_extra {
            if let Some(&src_gid) = char_to_gid.get(&ch) {
                let dst_gid = advances.len() as u16;
                advances.push(tnum_adv);
                gsub_subs.push((src_gid, dst_gid));
            }
        }
        let num_glyphs = advances.len() as u16;
        let max_adv = advances.iter().copied().max().unwrap_or(500);

        let mut head = Vec::with_capacity(54);
        push_u16(&mut head, 1);
        push_u16(&mut head, 0);
        push_u32(&mut head, 0x0001_0000);
        push_u32(&mut head, 0);
        push_u32(&mut head, 0x5F0F_3CF5);
        push_u16(&mut head, 0x000B);
        push_u16(&mut head, 1000);
        head.extend_from_slice(&[0u8; 16]);
        push_i16(&mut head, 0);
        push_i16(&mut head, -200);
        push_i16(&mut head, max_adv as i16);
        push_i16(&mut head, 800);
        push_u16(&mut head, if weight >= 700 { 1 } else { 0 });
        push_u16(&mut head, 8);
        push_i16(&mut head, 2);
        push_i16(&mut head, 0);
        push_i16(&mut head, 0);

        let mut hhea = Vec::with_capacity(36);
        push_u16(&mut hhea, 1);
        push_u16(&mut hhea, 0);
        push_i16(&mut hhea, 800);
        push_i16(&mut hhea, -200);
        push_i16(&mut hhea, 0);
        push_u16(&mut hhea, max_adv);
        push_i16(&mut hhea, 0);
        push_i16(&mut hhea, 0);
        push_i16(&mut hhea, max_adv as i16);
        push_i16(&mut hhea, 1);
        push_i16(&mut hhea, 0);
        push_i16(&mut hhea, 0);
        hhea.extend_from_slice(&[0u8; 8]);
        push_i16(&mut hhea, 0);
        push_u16(&mut hhea, num_glyphs);

        let mut maxp = Vec::with_capacity(32);
        push_u32(&mut maxp, 0x0001_0000);
        push_u16(&mut maxp, num_glyphs);
        maxp.extend_from_slice(&[0u8; 26]);

        let mut os2 = vec![0u8; 78];
        os2[2..4].copy_from_slice(&500i16.to_be_bytes());
        os2[4..6].copy_from_slice(&weight.to_be_bytes());
        os2[6..8].copy_from_slice(&5u16.to_be_bytes());
        let fs_sel: u16 = if weight >= 700 { 0x0020 } else { 0x0040 };
        os2[62..64].copy_from_slice(&fs_sel.to_be_bytes());
        os2[64..66].copy_from_slice(&0x0020u16.to_be_bytes());
        os2[66..68].copy_from_slice(&0xFFFFu16.to_be_bytes());
        os2[68..70].copy_from_slice(&800i16.to_be_bytes());
        os2[70..72].copy_from_slice(&(-200i16).to_be_bytes());
        os2[74..76].copy_from_slice(&800u16.to_be_bytes());
        os2[76..78].copy_from_slice(&200u16.to_be_bytes());

        let mut hmtx = Vec::with_capacity(advances.len() * 4);
        for adv in advances {
            push_u16(&mut hmtx, adv);
            push_i16(&mut hmtx, 0);
        }

        let loca = vec![0u8; (num_glyphs as usize + 1) * 2];
        let glyf = vec![0u8; 4];
        let mut post = vec![0u8; 32];
        post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

        let mut tables: Vec<([u8; 4], Vec<u8>)> = vec![
            (*b"OS/2", os2),
            (*b"cmap", build_cmap_format4(&cmap_entries)),
            (*b"glyf", glyf),
            (*b"head", head),
            (*b"hhea", hhea),
            (*b"hmtx", hmtx),
            (*b"loca", loca),
            (*b"maxp", maxp),
            (*b"name", build_name_table(family, subfamily)),
            (*b"post", post),
        ];
        if !gsub_subs.is_empty() {
            tables.push((*b"GSUB", build_gsub_tnum(&gsub_subs)));
        }
        tables.sort_by_key(|(tag, _)| *tag);

        let num_tables = tables.len() as u16;
        let mut search_range = 16u16;
        let mut entry_selector = 0u16;
        while search_range * 2 <= num_tables * 16 {
            search_range *= 2;
            entry_selector += 1;
        }
        let range_shift = num_tables * 16 - search_range;

        let mut sfnt = Vec::new();
        push_u32(&mut sfnt, 0x0001_0000);
        push_u16(&mut sfnt, num_tables);
        push_u16(&mut sfnt, search_range);
        push_u16(&mut sfnt, entry_selector);
        push_u16(&mut sfnt, range_shift);

        let mut offset = 12u32 + u32::from(num_tables) * 16;
        for (tag, data) in &tables {
            sfnt.extend_from_slice(tag);
            push_u32(&mut sfnt, sfnt_checksum(data));
            push_u32(&mut sfnt, offset);
            push_u32(&mut sfnt, data.len() as u32);
            offset += ((data.len() as u32) + 3) & !3;
        }
        for (_, data) in &tables {
            sfnt.extend_from_slice(data);
            while !sfnt.len().is_multiple_of(4) {
                sfnt.push(0);
            }
        }
        Blob::new(Arc::new(sfnt))
    }

    fn latin_test_fonts() -> (Blob<u8>, Blob<u8>) {
        let mut regular_glyphs = Vec::new();
        let mut bold_glyphs = Vec::new();
        for ch in ' '..='~' {
            let reg_adv = match ch {
                'i' | 'l' | '!' | '.' | ',' => 260,
                '1' => 420,
                '8' => 700,
                'M' | 'W' => 920,
                ' ' => 300,
                _ => 560,
            };
            let bold_adv = match ch {
                'i' | 'l' | '!' | '.' | ',' => 320,
                '1' => 480,
                '8' => 760,
                'M' | 'W' => 1140,
                ' ' => 320,
                _ => 660,
            };
            regular_glyphs.push((ch, reg_adv));
            bold_glyphs.push((ch, bold_adv));
        }
        let regular = build_synthetic_ttf(
            "TestSans",
            "Regular",
            400,
            500,
            &regular_glyphs,
            &[('1', 700)],
        );
        let bold = build_synthetic_ttf("TestSans", "Bold", 700, 500, &bold_glyphs, &[('1', 760)]);
        (regular, bold)
    }

    fn cjk_fallback_test_font() -> Blob<u8> {
        let glyphs = [('日', 1200), ('本', 1200), ('語', 1200), ('メ', 1100), ('ニ', 1100)];
        build_synthetic_ttf("TestCJK", "Regular", 400, 500, &glyphs, &[])
    }

    struct FallbackGate {
        state: Mutex<GateState>,
        cv: Condvar,
    }

    struct GateState {
        entered: bool,
        released: bool,
    }

    impl FallbackGate {
        fn new(released: bool) -> Arc<Self> {
            Arc::new(Self { state: Mutex::new(GateState { entered: false, released }), cv: Condvar::new() })
        }

        fn arrive_and_wait(&self) {
            let mut state = self.state.lock().unwrap();
            state.entered = true;
            self.cv.notify_all();
            while !state.released {
                state = self.cv.wait(state).unwrap();
            }
        }

        fn wait_until_entered(&self) {
            let mut state = self.state.lock().unwrap();
            while !state.entered {
                state = self.cv.wait(state).unwrap();
            }
        }

        fn release(&self) {
            self.state.lock().unwrap().released = true;
            self.cv.notify_all();
        }
    }

    struct GuardedFontSource {
        ui_thread: ThreadId,
        ui_opens: Arc<AtomicUsize>,
        bg_initial_opens: Arc<AtomicUsize>,
        bg_fallback_opens: Arc<AtomicUsize>,
        initial: Vec<FontPackage>,
        fallback_glyphs: HashMap<char, FontPackage>,
        fallback_gate: Option<Arc<FallbackGate>>,
    }

    impl GuardedFontSource {
        fn assert_off_ui_thread(&self) {
            if std::thread::current().id() == self.ui_thread {
                self.ui_opens.fetch_add(1, Ordering::AcqRel);
                panic!("filesystem font access on UI thread");
            }
        }
    }

    impl FontSource for GuardedFontSource {
        fn load_initial(&mut self) -> Vec<FontPackage> {
            self.assert_off_ui_thread();
            self.bg_initial_opens.fetch_add(1, Ordering::AcqRel);
            self.initial.clone()
        }

        fn load_fallback(&mut self, query: FallbackQuery) -> Option<FontPackage> {
            self.assert_off_ui_thread();
            if let Some(gate) = &self.fallback_gate {
                gate.arrive_and_wait();
            }
            self.bg_fallback_opens.fetch_add(1, Ordering::AcqRel);
            self.fallback_glyphs.get(&query.ch).cloned()
        }
    }

    #[test]
    fn text_measure_cache_reuses_identical_measurements() {
        let mut measurer = CountingMeasurer { calls: 0, advance_px: 8.0 };
        let mut cache = TextMeasureCache::new();
        let mut ctx = BuildMeasureCtx::new(&mut measurer, &mut cache);
        let s1 = ctx.measure("Export", 12.0, 500.0, None);
        let s2 = ctx.measure("Export", 12.0, 500.0, None);
        let s3 = ctx.measure("Export", 12.0, 500.0, Some(30.0));
        assert_eq!(s1, Size::new(48.0, 15.0));
        assert_eq!(s2, s1);
        assert_eq!(s3, Size::new(30.0, 15.0));
        assert_eq!(measurer.calls, 2);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn t13_hangul_cjk_thai_and_vietnamese_shape_from_fonts_that_map_each_character_in_the_ui_locale() {
        let glyphs = |text: &str| { let mut chars: Vec<_> = text.chars().map(|ch| (ch, 900)).collect(); chars.sort(); chars.dedup(); chars };
        let decomposer_chars = "日本語简体中文\u{1112}\u{1161}\u{11AB}\u{1100}\u{116E}\u{11A8}\u{110B}\u{1165}e\u{0302}\u{0301}\u{0323}";
        let decomposer = FontPackage::fallback(vec![build_synthetic_ttf("Decomposer", "Regular", 400, 500, &glyphs(decomposer_chars), &[])]);
        let hangul = FontPackage::fallback(vec![build_synthetic_ttf("Hangul", "Regular", 400, 500, &glyphs("한국어"), &[])]);
        let viet = FontPackage::fallback(vec![build_synthetic_ttf("Viet", "Regular", 400, 500, &glyphs("ếệ"), &[])]);
        let thai = FontPackage::fallback(vec![build_synthetic_ttf("Thai", "Regular", 400, 500, &glyphs("ภาษไทย"), &[])]);
        let mut fallback_glyphs = HashMap::new();
        for (chars, package) in [(decomposer_chars, &decomposer), ("한국어", &hangul), ("ếệ", &viet), ("ภาษไทย", &thai)] {
            for ch in chars.chars() { fallback_glyphs.insert(ch, package.clone()); }
        }
        let store = ResidentFontStore::with_source(GuardedFontSource {
            ui_thread: std::thread::current().id(), ui_opens: Arc::default(), bg_initial_opens: Arc::default(),
            bg_fallback_opens: Arc::default(), fallback_gate: None,
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![build_synthetic_ttf("TestSans", "Regular", 400, 500, &glyphs("TingVte "), &[])])],
            fallback_glyphs,
        });
        store.wait_until_ready();
        let epoch = store.epoch();
        assert!(store.set_locale("ko") && !store.set_locale("ko") && store.epoch() > epoch);
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        assert_eq!(measurer.locale, Language::parse("ko").ok());
        let settle = |measurer: &mut ParleyTextMeasurer, text: &str| for _ in 0..3 {
            measurer.sync_fonts();
            measurer.measure(text, 16.0, 400.0, None);
            store.wait_idle();
        };
        settle(&mut measurer, "日本語 简体中文");
        for text in ["한국어", "Tiếng Việt", "ภาษาไทย", "日本語", "简体中文"] {
            settle(&mut measurer, text);
            let (mut font_cx, _, _) = store.snapshot_font_context();
            let mut layout_cx = LayoutContext::<()>::new();
            let mut builder = layout_cx.ranged_builder(&mut font_cx, text, 1.0, true);
            builder.push_default(StyleProperty::FontSize(16.0));
            builder.push_default(StyleProperty::Locale(store.locale()));
            builder.push_default(StyleProperty::FontFamily(FontFamily::List([FontFamilyName::Generic(GenericFamily::SansSerif)][..].into())));
            let mut layout: Layout<()> = builder.build(text);
            layout.break_all_lines(None);
            for run in layout.lines().flat_map(|line| line.runs()) {
                for cluster in run.clusters().filter(|cluster| !cluster.is_space_or_nbsp()) {
                    let source = &text[cluster.text_range()];
                    assert!(cluster.glyphs().all(|g| g.id != 0), "{text}: {source} has a missing glyph");
                    assert!(source.chars().all(|ch| font_maps_char(run.font(), ch)), "{text}: {source} was decomposed into a font without it");
                    assert_eq!(cluster.glyphs().count(), source.chars().count(), "{text}: {source} shapes to precomposed glyphs");
                }
            }
        }
    }

    #[test]
    fn a_font_that_comes_later_is_asked_for_once_and_measures_ahead_of_the_fallbacks() {
        let latin = build_synthetic_ttf("TestSans", "Regular", 400, 500, &[('A', 400)], &[]);
        let thai = build_synthetic_ttf("Thai fallback", "Regular", 400, 500, &[('ก', 500)], &[]);
        let han = build_synthetic_ttf("Han fallback", "Regular", 400, 500, &[('中', 1000), ('ก', 1000)], &[]);
        let store = ResidentFontStore::from_packages(vec![
            FontPackage::generic(GenericFamily::SansSerif, vec![latin]), FontPackage::fallback(vec![thai]),
        ]);
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        store.set_locale("en");
        store.find_fonts(&["ja", "zh"], '中', Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }));
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        assert_eq!(measurer.measure("ก", 20.0, 400.0, None).width, 10.);
        assert!(!store.awaits_font() && !measurer.has_unresolved(), "letters that are here ask for nothing");
        for _ in 0..2 { measurer.measure("中", 20.0, 400.0, None); }
        assert!(store.awaits_font() && !store.locale_awaits_font() && measurer.has_unresolved());
        store.set_locale("zh-Hans");
        assert!(store.locale_awaits_font());
        assert_eq!(woken.load(Ordering::Relaxed), 1);
        let epoch = store.epoch();
        store.letters_settled(|query| query.ch == '中', Some(FontPackage::fallback(vec![han])));
        assert!(!store.awaits_font() && !store.locale_awaits_font() && store.epoch() > epoch);
        store.set_locale("ja");
        assert!(!store.awaits_font(), "the font that is here serves every East Asian interface");
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        assert_eq!([measurer.measure("中", 20.0, 400.0, None).width, measurer.measure("ก", 20.0, 400.0, None).width], [20., 20.]);

        let eastern = ResidentFontStore::from_packages(Vec::new());
        let count = woken.clone();
        eastern.set_locale("ja");
        eastern.find_fonts(&["ja", "zh"], '中', Arc::new(move || { count.fetch_add(1, Ordering::Relaxed); }));
        assert_eq!(woken.load(Ordering::Relaxed), 2, "an East Asian interface asks before anything is measured");
    }

    #[test]
    fn letters_wait_for_their_own_font_and_only_letters_without_one_show_a_box() {
        let latin = build_synthetic_ttf("TestSans", "Regular", 400, 500, &[('A', 400), ('❤', 400)], &[]);
        let emoji = build_synthetic_ttf("Emoji", "Regular", 400, 500, &[('✨', 1200), ('✅', 1200)], &[]);
        let store = ResidentFontStore::from_packages(vec![FontPackage::generic(GenericFamily::SansSerif, vec![latin])]);
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        measurer.measure("✨", 20.0, 400.0, None);
        store.find_fonts(&["ja"], '一', Arc::new(|| {}));
        assert!(store.awaits_font(), "a letter measured before the fonts can be read is not forgotten");
        measurer.measure("Aক✅A\u{309}", 20.0, 400.0, None);
        let is_emoji = |query: &FallbackQuery| query.is_emoji;
        assert!(store.wanted_letter().is_some_and(|query| is_emoji(&query)));
        store.letters_settled(is_emoji, Some(FontPackage::generic(GenericFamily::Emoji, vec![emoji])));
        assert!(store.awaits_font() && store.wanted_letter().is_some_and(|query| query.ch == 'ক'));
        let epoch = store.epoch();
        store.letters_settled(|query| query.ch == 'ক', None);
        assert_eq!(store.wanted_letter().map(|query| query.ch), Some('\u{309}'), "the A under the mark is here");
        store.letters_settled(|query| query.ch == '\u{309}', None);
        assert!(!store.awaits_font() && store.epoch() > epoch);
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        assert_eq!(measurer.measure("✨✅", 20.0, 400.0, None).width, 48.);
        measurer.measure("❤", 20.0, 400.0, None);
        assert!(!store.awaits_font());
        measurer.measure("❤\u{FE0F}", 20.0, 400.0, None);
        assert!(store.wanted_letter().is_some_and(|query| query.ch == '❤' && query.is_emoji), "a heart asked for in color waits for the colors");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn bundled_sans_wins_installed_names_and_editing_requests_the_system_script_fallback() {
        let installed = build_synthetic_ttf("TestSans", "Regular", 400, 500, &[('A', 400)], &[]);
        let bundled = build_synthetic_ttf("TestSans", "Regular", 400, 500, &[('A', 800)], &[]);
        let han = build_synthetic_ttf("Han fallback", "Regular", 400, 500, &[('中', 1000)], &[]);
        let opens = Arc::new(AtomicUsize::new(0));
        let store = ResidentFontStore::with_source(GuardedFontSource {
            ui_thread: std::thread::current().id(), ui_opens: Arc::default(), bg_initial_opens: Arc::default(),
            bg_fallback_opens: opens.clone(), fallback_gate: None,
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![installed])],
            fallback_glyphs: HashMap::from([('中', FontPackage::fallback(vec![han]))]),
        });
        store.wait_until_ready();
        store.register_resident_fonts(vec![FontPackage { blobs: vec![bundled.clone()], role: FontRole::BundledSans("TestSans") }]);
        let mut measurer = ParleyTextMeasurer::with_fonts(store.clone());
        assert_eq!(measurer.measure("AAAA", 20.0, 400.0, None).width, 64.);
        let mut editor = crate::text_edit::InlineTextEditor::with_fonts("AAAA", 20., 1., store.clone());
        assert_eq!(editor.paint_geometry(editor.box_rect).selection_rects[0].width, 64.);
        editor.set_text_and_select_end("A中");
        store.wait_idle();
        assert_eq!(opens.load(Ordering::Acquire), 1);
        editor.ime_state();
        assert_eq!(editor.paint_geometry(editor.box_rect).caret_rect.unwrap().x, 36.);
    }

    #[test]
    fn a_resident_store_installs_each_bundled_sans_once_without_a_loader() {
        let store = ResidentFontStore::from_packages(Vec::new());
        assert!(store.is_ready() && !store.request_fallback(FallbackQuery { ch: '中', family: GenericFamily::SansSerif, is_emoji: false }));
        let face = build_synthetic_ttf("TestSans", "Regular", 400, 500, &[('A', 800)], &[]);
        let bundled = || vec![FontPackage { blobs: vec![face.clone()], role: FontRole::BundledSans("TestSans") }];
        let epoch = store.register_resident_fonts(bundled());
        assert!(epoch > 0);
        assert_eq!(store.register_resident_fonts(bundled()), epoch);
        assert_eq!(ParleyTextMeasurer::with_fonts(store).measure("AAAA", 20.0, 400.0, None).width, 64.);
    }

    #[test]
    fn inline_editor_keeps_selection_when_locale_changes_before_resident_fonts_load() {
        let store = ResidentFontStore::from_packages(Vec::new());
        assert!(!store.has_fonts());
        assert!(store.set_locale("en") && store.epoch() > 0 && !store.has_fonts());
        let mut editor = crate::text_edit::InlineTextEditor::with_fonts("Photo", 14.0, 1.0, store.clone());
        assert_eq!(editor.selected_text(), Some("Photo"));
        assert!(store.set_locale("fr") && editor.sync_fonts());
        assert_eq!(editor.selected_text(), Some("Photo"));
        let (face, _) = latin_test_fonts();
        store.register_resident_fonts(vec![FontPackage::generic(GenericFamily::SansSerif, vec![face])]);
        assert!(store.has_fonts() && editor.sync_fonts());
        assert_eq!(editor.selected_text(), Some("Photo"));
        for ch in "Inks".chars() {
            let key = crate::text_edit::KeyPress { keysym: ch as u32, utf8: ch.to_string(), modifiers: Default::default() };
            assert_eq!(editor.handle_key(&key), crate::text_edit::InlineEditResult::Continue);
        }
        assert_eq!(editor.committed_text(), "Inks");
    }

    #[test]
    fn parley_measurer_shapes_and_caches_real_text() {
        shared_resident_fonts().wait_until_ready();
        let mut cached = CachedTextMeasurer::new();
        let narrow = cached.measure_simple("i", 14.67, 400.0, None);
        let wide = cached.measure_simple("MMMMMMMM", 14.67, 400.0, None);
        assert!(wide.width > narrow.width);
        assert!(wide.height >= 14.0);
        assert_eq!(cached.cache_len(), 2);
        let wide_again = cached.measure_simple("MMMMMMMM", 14.67, 400.0, None);
        assert_eq!(wide, wide_again);
        assert_eq!(cached.cache_len(), 2);
    }

    #[test]
    fn named_face_measures_its_own_advances_and_falls_back_to_desktop_sans() {
        let (regular, _) = latin_test_fonts();
        let dial = build_synthetic_ttf("TestDial", "Regular", 400, 500, &[('8', 250)], &[]);
        let store = ResidentFontStore::with_source(GuardedFontSource {
            ui_thread: std::thread::current().id(), ui_opens: Default::default(),
            bg_initial_opens: Default::default(), bg_fallback_opens: Default::default(),
            initial: vec![FontPackage::named(vec![dial]), FontPackage::generic(GenericFamily::SansSerif, vec![regular])],
            fallback_glyphs: HashMap::new(), fallback_gate: None,
        });
        store.wait_until_ready();
        let mut measurer = ParleyTextMeasurer::with_fonts(store);
        for size in [10., 20.] {
            let mut width = |family| measurer.measure_styled(TextMeasureRequest::new("8888", TextStyle::new(size).with_family(family))).width;
            assert!((width(FontFamilyKind::Named("TestDial")) - size).abs() < 0.01);
            assert!((width(FontFamilyKind::SansSerif) - size * 2.8).abs() < 0.01);
            assert_eq!(width(FontFamilyKind::Named("Unknown")), width(FontFamilyKind::SansSerif));
        }
    }

    #[test]
    fn cached_layout_breaks_long_words_only_when_the_text_style_requests_it() {
        let (font, _) = latin_test_fonts();
        let store = ResidentFontStore::with_source(GuardedFontSource {
            ui_thread: std::thread::current().id(), ui_opens: Default::default(),
            bg_initial_opens: Default::default(), bg_fallback_opens: Default::default(),
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![font])],
            fallback_glyphs: HashMap::new(), fallback_gate: None,
        });
        store.wait_until_ready();
        let mut cached = CachedTextMeasurer::with_fonts(store);
        let mut measure = cached.as_ctx();
        let style = TextStyle::new(10.);
        let run = |style| TextMeasureRequest::new("88888888", style).with_max_width(Some(28.));
        let whole = measure.measure_styled(run(style));
        let wrapped = measure.measure_styled(run(style.with_wrap(ctk_scene::TextWrap::WordChar)));
        assert_eq!((whole.width, wrapped.width), (56., 28.));
        assert!(wrapped.height > whole.height);
        assert_eq!(measure.measure_styled(run(style)), whole);
    }

    #[test]
    fn first_menu_open_has_zero_ui_opens_and_keeps_parley_weights_and_features() {
        let (regular, bold) = latin_test_fonts();
        let ui_opens = Arc::new(AtomicUsize::new(0));
        let bg_initial = Arc::new(AtomicUsize::new(0));
        let bg_fallback = Arc::new(AtomicUsize::new(0));
        let source = GuardedFontSource {
            ui_thread: std::thread::current().id(),
            ui_opens: Arc::clone(&ui_opens),
            bg_initial_opens: Arc::clone(&bg_initial),
            bg_fallback_opens: Arc::clone(&bg_fallback),
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![regular, bold])],
            fallback_glyphs: HashMap::new(),
            fallback_gate: None,
        };
        let store = ResidentFontStore::with_source(source);
        store.wait_until_ready();
        assert_eq!(bg_initial.load(Ordering::Acquire), 1);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);

        let mut cached = CachedTextMeasurer::with_fonts(Arc::clone(&store));
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut save = PopupItemSpec::command("Save", Some(1u32));
        save.shortcut = Some("Ctrl+S".into());
        let menu = {
            let mut bctx = cached.as_ctx();
            PopupModel::from_sections_measured(
                1,
                "file",
                "File".into(),
                vec![vec![save, PopupItemSpec::command("MMMMMMMM", Some(2u32))]],
                Rect::new(0.0, 0.0, 48.0, 24.0),
                &menu_style,
                &mut bctx,
            )
        };
        assert!(menu.logical_size[0] as f32 >= menu_style.min_width);

        let narrow_same_len = cached.measure_simple("iiii", 16.0, 400.0, None);
        let wide_same_len = cached.measure_simple("MMMM", 16.0, 400.0, None);
        assert!(wide_same_len.width > narrow_same_len.width * 2.5);

        let regular_w = cached.measure_simple("MMMM", 16.0, 400.0, None).width;
        let bold_w = cached.measure_simple("MMMM", 16.0, 700.0, None).width;
        assert!(bold_w > regular_w * 1.15);

        let prop_ones = cached
            .measure(TextMeasureRequest::new("1111", TextStyle::new(16.0).with_tabular_nums(false)))
            .width;
        let tnum_ones = cached
            .measure(TextMeasureRequest::new("1111", TextStyle::new(16.0).with_tabular_nums(true)))
            .width;
        let eights = cached
            .measure(TextMeasureRequest::new("8888", TextStyle::new(16.0).with_tabular_nums(true)))
            .width;
        assert!(tnum_ones > prop_ones * 1.4);
        assert!((tnum_ones - eights).abs() < 0.5);

        assert_eq!(ui_opens.load(Ordering::Acquire), 0);
        assert_eq!(bg_fallback.load(Ordering::Acquire), 0);
    }

    #[test]
    fn unseen_fallback_loads_async_and_invalidates_cached_measurement_at_the_next_sync() {
        let (regular, bold) = latin_test_fonts();
        let cjk = cjk_fallback_test_font();
        let ui_opens = Arc::new(AtomicUsize::new(0));
        let bg_initial = Arc::new(AtomicUsize::new(0));
        let bg_fallback = Arc::new(AtomicUsize::new(0));
        let gate = FallbackGate::new(false);
        let mut fallback_glyphs = HashMap::new();
        let cjk_pkg = FontPackage::script_fallback(Script::from_bytes(*b"Hani"), vec![cjk.clone()]);
        fallback_glyphs.insert('日', cjk_pkg.clone());
        fallback_glyphs.insert('本', cjk_pkg.clone());
        fallback_glyphs.insert('語', cjk_pkg);

        let source = GuardedFontSource {
            ui_thread: std::thread::current().id(),
            ui_opens: Arc::clone(&ui_opens),
            bg_initial_opens: Arc::clone(&bg_initial),
            bg_fallback_opens: Arc::clone(&bg_fallback),
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![regular, bold])],
            fallback_glyphs,
            fallback_gate: Some(Arc::clone(&gate)),
        };
        let store = ResidentFontStore::with_source(source);
        store.wait_until_ready();
        let initial_epoch = store.epoch();

        let wakes = Arc::new(AtomicUsize::new(0));
        let last_wake_epoch = Arc::new(AtomicU64::new(0));
        let wakes_cb = Arc::clone(&wakes);
        let wake_epoch_cb = Arc::clone(&last_wake_epoch);
        store.set_on_change(Some(Arc::new(move |epoch| {
            wakes_cb.fetch_add(1, Ordering::AcqRel);
            wake_epoch_cb.store(epoch, Ordering::Release);
        })));

        let mut cached = CachedTextMeasurer::with_fonts(Arc::clone(&store));
        let ascii_before = cached.measure_simple("Export", 16.0, 400.0, None);
        let cjk_before = cached.measure_simple("日本語", 16.0, 400.0, None);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);
        assert_eq!(store.epoch(), initial_epoch);

        gate.wait_until_entered();
        let cjk_cached_while_loading = cached.measure_simple("日本語", 16.0, 400.0, None);
        assert_eq!(cjk_cached_while_loading, cjk_before);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);

        gate.release();
        store.wait_idle();

        assert!(store.epoch() > initial_epoch);
        assert_eq!(wakes.load(Ordering::Acquire), 1);
        assert_eq!(last_wake_epoch.load(Ordering::Acquire), store.epoch());
        assert_eq!(bg_fallback.load(Ordering::Acquire), 1);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);

        assert_eq!(cached.measure_simple("日本語", 16.0, 400.0, None), cjk_before,
            "a pass that straddles the fallback load keeps measuring with the faces it started with");
        assert!(cached.sync_fonts());
        let cjk_after = cached.measure_simple("日本語", 16.0, 400.0, None);
        assert!(cjk_after.width > cjk_before.width * 2.0);
        assert!((cjk_after.width - 57.6).abs() < 1.0);

        let ascii_after = cached.measure_simple("Export", 16.0, 400.0, None);
        assert_eq!(ascii_after, ascii_before);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);
    }

    #[test]
    fn menu_open_with_unseen_fallback_invalidates_via_build_measure_ctx() {
        let (regular, bold) = latin_test_fonts();
        let cjk = cjk_fallback_test_font();
        let ui_opens = Arc::new(AtomicUsize::new(0));
        let bg_initial = Arc::new(AtomicUsize::new(0));
        let bg_fallback = Arc::new(AtomicUsize::new(0));
        let gate = FallbackGate::new(false);
        let mut fallback_glyphs = HashMap::new();
        let cjk_pkg = FontPackage::fallback(vec![cjk]);
        for ch in ['日', '本', '語', 'メ', 'ニ'] {
            fallback_glyphs.insert(ch, cjk_pkg.clone());
        }
        let store = ResidentFontStore::with_source(GuardedFontSource {
            ui_thread: std::thread::current().id(),
            ui_opens: Arc::clone(&ui_opens),
            bg_initial_opens: Arc::clone(&bg_initial),
            bg_fallback_opens: Arc::clone(&bg_fallback),
            initial: vec![FontPackage::generic(GenericFamily::SansSerif, vec![regular, bold])],
            fallback_glyphs,
            fallback_gate: Some(Arc::clone(&gate)),
        });
        store.wait_until_ready();

        let theme = DefaultTheme::dark();
        let mut menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        menu_style.min_width = 40.0;
        menu_style.max_width = 600.0;
        let label = "日本語日本語日本語日本語";

        let mut cached = CachedTextMeasurer::with_fonts(Arc::clone(&store));
        let before = {
            let mut bctx = cached.as_ctx();
            PopupModel::from_sections_measured(
                1,
                "m",
                "Menu".into(),
                vec![vec![PopupItemSpec::command(label, Some(1u32))]],
                Rect::new(0.0, 0.0, 40.0, 24.0),
                &menu_style,
                &mut bctx,
            )
        };
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);

        gate.wait_until_entered();
        gate.release();
        store.wait_idle();

        let after = {
            let mut bctx = cached.as_ctx();
            PopupModel::from_sections_measured(
                2,
                "m",
                "Menu".into(),
                vec![vec![PopupItemSpec::command(label, Some(1u32))]],
                Rect::new(0.0, 0.0, 40.0, 24.0),
                &menu_style,
                &mut bctx,
            )
        };
        assert!(after.logical_size[0] > before.logical_size[0] + 60);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);
        assert_eq!(bg_fallback.load(Ordering::Acquire), 1);
    }

    #[test]
    fn cold_start_before_preload_completes_never_blocks_and_invalidates_at_the_next_sync() {
        let (regular, bold) = latin_test_fonts();
        let ui_opens = Arc::new(AtomicUsize::new(0));
        let gate = FallbackGate::new(false);

        struct GatedInitialSource {
            ui_thread: ThreadId,
            ui_opens: Arc<AtomicUsize>,
            gate: Arc<FallbackGate>,
            packages: Vec<FontPackage>,
        }

        impl FontSource for GatedInitialSource {
            fn load_initial(&mut self) -> Vec<FontPackage> {
                if std::thread::current().id() == self.ui_thread {
                    self.ui_opens.fetch_add(1, Ordering::AcqRel);
                    panic!("filesystem font access on UI thread");
                }
                self.gate.arrive_and_wait();
                self.packages.clone()
            }

            fn load_fallback(&mut self, _query: FallbackQuery) -> Option<FontPackage> {
                None
            }
        }

        let store = ResidentFontStore::with_source(GatedInitialSource {
            ui_thread: std::thread::current().id(),
            ui_opens: Arc::clone(&ui_opens),
            gate: Arc::clone(&gate),
            packages: vec![FontPackage::generic(GenericFamily::SansSerif, vec![regular, bold])],
        });
        gate.wait_until_entered();

        let mut cached = CachedTextMeasurer::with_fonts(Arc::clone(&store));
        let provisional = cached.measure_simple("iiii", 16.0, 400.0, None);
        assert!(provisional.width > 0.0);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);

        gate.release();
        store.wait_until_ready();
        assert_eq!(cached.measure_simple("iiii", 16.0, 400.0, None), provisional);
        assert!(cached.sync_fonts());

        let shaped = cached.measure_simple("iiii", 16.0, 400.0, None);
        assert!((shaped.width - 16.64).abs() < 1.0);
        assert!((shaped.width - provisional.width).abs() > 5.0);
        assert_eq!(ui_opens.load(Ordering::Acquire), 0);
    }
}
