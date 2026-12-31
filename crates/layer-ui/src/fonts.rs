use crate::{Localizer, MessageId, UiLanguage, device_fonts::DeviceFamily, font_replacements::stand_in, search};
use font_library::{Drawn, Face, Letters, Stated, Style, library};
use layer_core::authored::text::{CharStyle, FontDescriptor, FontSlant, ParagraphStyle, StandIn, Story, Tag4, TextCase, WritingMode};
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeMap, HashMap}, sync::Arc};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

const RECENT_FONTS: usize = 8;
const CLOSE_ENOUGH: u8 = 3;
const LONGEST_SAMPLE: usize = 48;
const SHORT_SAMPLE: usize = 8;
const EAST_ASIAN_SAMPLES: [&str; 6] = ["밤하늘 별빛", "春风十里", "夜空のムコウ", "ドカッ！", "ひみつ", "明月星光"];
const OTHER_SAMPLES: [&str; 16] = [
    "ليلة هادئة", "ราตรีสวัสดิ์", "לילה טוב", "शुभ रात्रि", "শুভ রাত্রি", "ਸ਼ੁਭ ਰਾਤ", "શુભ રાત્રિ", "இனிய இரவு", "శుభ రాత్రి", "ಶುಭ ರಾತ್ರಿ", "ശുഭ രാത്രി", "ຝັນດີ",
    "រាត្រីសួស្តី", "ღამე მშვიდობისა", "Բարի գիշեր", "ደህና ደር",
];
const SAMPLE_SIZE: f64 = 27. * crate::font_pictures::FONT_PICTURE_SCALE as f64;
const MENU_FONT: &str = "noto-sans-cjk";
const LATIN_OF_MENU_FONT: &str = "open-sans";
const BOLD: u8 = 1;
const ITALIC: u8 = 2;
pub(crate) const REGULAR: f64 = 400.;
pub(crate) const LOOKS_BOLD: f64 = 600.;
pub(crate) const HEAVY: f32 = 700.;

crate::variants! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum FontGroup {
        Recent, Own, Comic, Handwriting, Titles, Plain, Book, Retro, Fantasy, Pixel,
        Japanese, Korean, Chinese, Arabic, Thai, Device,
    }
}

impl FontGroup {
    const STYLES: [Self; 8] = [Self::Comic, Self::Handwriting, Self::Titles, Self::Plain, Self::Book, Self::Retro, Self::Fantasy, Self::Pixel];
    const SCRIPTS: [Self; 5] = [Self::Japanese, Self::Korean, Self::Chinese, Self::Arabic, Self::Thai];

    fn library_name(self) -> &'static str {
        match self {
            Self::Comic => "comic", Self::Handwriting => "hand", Self::Titles => "title", Self::Plain => "plain",
            Self::Book => "book", Self::Retro => "retro", Self::Fantasy => "fantasy", Self::Pixel => "pixel",
            Self::Japanese => "ja", Self::Korean => "ko", Self::Chinese => "zh", Self::Arabic => "ar", Self::Thai => "th",
            Self::Recent | Self::Own | Self::Device => "",
        }
    }
    pub fn library_fonts(self) -> &'static [String] {
        library().groups.iter().find(|(name, _)| name == self.library_name()).map_or(&[], |(_, fonts)| fonts)
    }
    fn lists(self, font: &str) -> bool { self.library_fonts().iter().any(|id| id == font) }
    fn first_listing(font: &str) -> Option<Self> { Self::STYLES.into_iter().chain(Self::SCRIPTS).find(|group| group.lists(font)) }
    fn samples(self, font: &str) -> &'static [&'static str] {
        match self {
            Self::Japanese => &[EAST_ASIAN_SAMPLES[2], EAST_ASIAN_SAMPLES[3], EAST_ASIAN_SAMPLES[4]],
            Self::Korean => &[EAST_ASIAN_SAMPLES[0]],
            Self::Chinese => &[EAST_ASIAN_SAMPLES[1], EAST_ASIAN_SAMPLES[5]],
            Self::Arabic if font == "noto-nastaliq-urdu" => &["خاموش رات"],
            Self::Arabic => &[OTHER_SAMPLES[0]],
            Self::Thai => &[OTHER_SAMPLES[1]],
            _ => &["Moon Rag 27", "27:48"],
        }
    }
    pub fn label(self) -> MessageId {
        match self {
            Self::Recent => MessageId::BRUSH_LIBRARY_RECENT, Self::Own => MessageId::FONTS_GROUP_OWN,
            Self::Comic => MessageId::FONTS_GROUP_COMIC, Self::Handwriting => MessageId::FONTS_GROUP_HANDWRITING,
            Self::Titles => MessageId::FONTS_GROUP_TITLES, Self::Plain => MessageId::FONTS_GROUP_PLAIN,
            Self::Book => MessageId::FONTS_GROUP_BOOK, Self::Retro => MessageId::FONTS_GROUP_RETRO,
            Self::Fantasy => MessageId::FONTS_GROUP_FANTASY, Self::Pixel => MessageId::FONTS_GROUP_PIXEL,
            Self::Japanese => MessageId::FONTS_GROUP_JAPANESE, Self::Korean => MessageId::FONTS_GROUP_KOREAN,
            Self::Chinese => MessageId::FONTS_GROUP_CHINESE, Self::Arabic => MessageId::FONTS_GROUP_ARABIC,
            Self::Thai => MessageId::FONTS_GROUP_THAI, Self::Device => MessageId::FONTS_GROUP_DEVICE,
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Self::Recent => "layer-star-symbolic", Self::Own => "layer-document-edit-symbolic",
            Self::Comic => "font-comic", Self::Handwriting => "font-handwriting", Self::Titles => "font-titles", Self::Plain => "font-plain",
            Self::Book => "font-book", Self::Retro => "font-retro", Self::Fantasy => "font-fantasy", Self::Pixel => "font-pixel",
            Self::Japanese => "font-japanese", Self::Korean => "font-korean", Self::Chinese => "font-chinese",
            Self::Arabic => "font-arabic", Self::Thai => "font-thai", Self::Device => "font-device",
        }
    }
    fn also_called(self) -> Option<MessageId> {
        Some(match self {
            Self::Comic => MessageId::FONTS_WORDS_COMIC, Self::Handwriting => MessageId::FONTS_WORDS_HANDWRITING,
            Self::Titles => MessageId::FONTS_WORDS_TITLES, Self::Plain => MessageId::FONTS_WORDS_PLAIN,
            Self::Book => MessageId::FONTS_WORDS_BOOK, Self::Retro => MessageId::FONTS_WORDS_RETRO,
            Self::Pixel => MessageId::FONTS_WORDS_PIXEL,
            _ => return None,
        })
    }
    fn of_language(language: UiLanguage) -> Option<Self> {
        Some(match language {
            UiLanguage::Japanese => Self::Japanese,
            UiLanguage::Korean => Self::Korean,
            UiLanguage::SimplifiedChinese | UiLanguage::TraditionalChinese => Self::Chinese,
            UiLanguage::Thai => Self::Thai,
            _ => return None,
        })
    }
    pub(crate) fn of_script(letters: &str, language: Option<&str>, interface: UiLanguage) -> Option<Self> {
        let script = |letter: char| Some(match u32::from(letter) {
            0x3041..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => Self::Japanese,
            0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => Self::Korean,
            0x3005 | 0x3007 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x3FFFF => Self::Chinese,
            0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFE => Self::Arabic,
            0x0E00..=0x0E7F => Self::Thai,
            _ => return None,
        });
        match letters.chars().find_map(script)? {
            Self::Chinese => letters.chars().filter_map(script).find(|group| matches!(group, Self::Japanese | Self::Korean))
                .or_else(|| language.and_then(|tag| [("ja", Self::Japanese), ("ko", Self::Korean), ("zh", Self::Chinese)].into_iter()
                    .find_map(|(start, group)| tag.to_ascii_lowercase().starts_with(start).then_some(group))))
                .or_else(|| Self::of_language(interface).filter(|group| *group != Self::Thai))
                .or(Some(Self::Chinese)),
            group => Some(group),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FontPick {
    pub font: Arc<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub like: Option<Arc<str>>,
}
impl FontPick {
    pub fn plain(font: impl Into<Arc<str>>) -> Self { Self { font: font.into(), like: None } }
    pub fn seen_in(self, group: Option<FontGroup>) -> FontPreview {
        let script = group.filter(|group| FontGroup::SCRIPTS.contains(group) && group.lists(&self.font) && FontGroup::first_listing(&self.font) != Some(*group));
        FontPreview { pick: self, script }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontPreview { pub pick: FontPick, pub script: Option<FontGroup> }

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontMemory {
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::lenient::vec")]
    pub favorites: Vec<FontPick>,
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::lenient::vec")]
    pub recent: Vec<FontPick>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", deserialize_with = "crate::lenient::map")]
    pub groups: BTreeMap<String, FontGroup>,
}
impl FontMemory {
    pub fn is_default(&self) -> bool { *self == Self::default() }
    pub fn used(&mut self, pick: FontPick, group: Option<FontGroup>) {
        if let Some(group) = group { self.groups.insert(pick.font.to_string(), group); }
        self.recent.retain(|known| known.font != pick.font);
        self.recent.insert(0, pick);
        let mut others = 0;
        self.recent.retain(|known| {
            others += usize::from(!self.favorites.iter().any(|favorite| favorite.font == known.font));
            others <= RECENT_FONTS
        });
    }
    pub fn set_favorite(&mut self, pick: FontPick, favorite: bool) {
        self.favorites.retain(|known| known.font != pick.font);
        if favorite { self.favorites.push(pick); }
    }
    pub fn is_favorite(&self, font: &str) -> bool { self.favorites.iter().any(|known| *known.font == *font) }
    fn listed(&self) -> Vec<FontPick> {
        let recent = self.recent.iter().filter(|pick| !self.is_favorite(&pick.font));
        self.favorites.iter().chain(recent).cloned().collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Emphasis { pub bold: bool, pub italic: bool }

#[derive(Clone, Debug, PartialEq)]
pub struct AddedFont { pub id: Arc<str>, pub name: Arc<str>, pub letters: Letters, pub descriptor: FontDescriptor }

#[derive(Clone, Debug, Default)]
pub struct KnownFonts { pub added: Arc<[AddedFont]>, pub device: Arc<[Arc<DeviceFamily>]>, pub device_asks: bool }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FontWords { pub text: Arc<str>, pub language: Option<Arc<str>>, pub case: Option<TextCase>, pub typed: bool, pub look: Option<(CharStyle, FontDescriptor)> }

impl FontWords {
    pub fn of(text: &str, selected: std::ops::Range<usize>, style: Option<&CharStyle>, l: &Localizer) -> Self {
        let line = if selected.is_empty() {
            let start = text[..selected.start].rfind('\n').map_or(0, |at| at + 1);
            let end = text[selected.start..].find('\n').map_or(text.len(), |at| selected.start + at);
            around(&text[start..end], selected.start - start)
        } else { &text[selected] };
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() { return Self { text: l.text(MessageId::FONTS_PHRASE), ..Self::default() }; }
        let kept = line.char_indices().nth(2 * LONGEST_SAMPLE).map_or(line.len(), |(at, _)| at);
        let (language, case) = style.map_or((None, None), |style| (style.language.clone(), style.case));
        Self { text: line[..kept].into(), language, case, typed: true, look: None }
    }
    pub fn worn(self, style: &CharStyle, fonts: &[FontDescriptor]) -> Self {
        let look = CharStyle { axes: style.axes.clone(), synthesis: style.synthesis, ..CharStyle::new(0) };
        Self { look: fonts.get(style.face as usize).map(|font| (look, font.clone())), ..self }
    }
    fn drawn(&self) -> String {
        match self.case {
            Some(TextCase::Uppercase) => self.text.to_uppercase(),
            Some(TextCase::Lowercase) => self.text.to_lowercase(),
            _ => self.text.to_string(),
        }.nfc().collect()
    }
    fn letters(&self) -> Vec<char> {
        let drawn = self.drawn();
        let letters: Vec<char> = drawn.chars().filter(|letter| letter.is_alphanumeric()).collect();
        if letters.is_empty() { drawn.chars().filter(|&letter| !letter.is_whitespace() && !draws_itself(letter)).collect() } else { letters }
    }
}

fn around(line: &str, caret: usize) -> &str {
    let count = line.chars().count();
    if count <= LONGEST_SAMPLE { return line; }
    let before = line[..caret].chars().count().saturating_sub(LONGEST_SAMPLE / 2).min(count - LONGEST_SAMPLE);
    let at = line.char_indices().nth(before).map_or(0, |(at, _)| at);
    if before == 0 { return line; }
    line[at..].find(char::is_whitespace).filter(|gap| at + gap < caret).map_or(&line[at..], |gap| line[at + gap..].trim_start())
}

fn script_of(text: &str) -> Option<FontGroup> { FontGroup::of_script(text, None, UiLanguage::English) }

fn draws_itself(letter: char) -> bool {
    matches!(u32::from(letter), 0x200D | 0x2600..=0x27BF | 0xE000..=0xF8FF | 0xFE00..=0xFE0F | 0x1F000..=0x1FAFF | 0xE0000..=0x10FFFF)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FontFit { All, Some, Nothing }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontNote { Missing, Sample, Like(Arc<str>) }
impl FontNote {
    pub fn text(&self, l: &Localizer) -> String {
        match self {
            Self::Missing => l.text(MessageId::FONTS_MISSING_LETTERS).to_string(),
            Self::Sample => l.text(MessageId::FONTS_SAMPLE).to_string(),
            Self::Like(name) => {
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("name", name.as_ref());
                l.format(MessageId::FONTS_LIKE, &args)
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FontRow { pub pick: FontPick, pub name: Arc<str>, pub note: Option<FontNote>, pub favorite: bool }

#[derive(Clone, Debug, Default)]
pub struct FontShelf { known: KnownFonts, device_places: HashMap<String, usize>, words: FontWords, letters: Vec<char>, sample: u64, fits: HashMap<Arc<str>, FontFit> }

impl FontShelf {
    pub fn know(&mut self, fonts: &KnownFonts) -> bool {
        let known = &self.known;
        let same = known.device_asks == fonts.device_asks && (Arc::ptr_eq(&known.added, &fonts.added) || known.added == fonts.added)
            && (Arc::ptr_eq(&known.device, &fonts.device) || known.device == fonts.device);
        if same { return false; }
        self.device_places = fonts.device.iter().enumerate().rev()
            .flat_map(|(at, family)| family.names().map(squeezed).chain([family.id.to_string()]).map(move |name| (name, at))).collect();
        self.known = fonts.clone();
        true
    }
    pub fn asks_for_device(&self) -> bool { self.known.device_asks }
    pub fn words(&self) -> &FontWords { &self.words }
    pub(crate) fn sample_serial(&self) -> u64 { self.sample }
    pub fn open(&mut self, words: FontWords) {
        let letters = words.letters();
        self.sample += u64::from(self.sample == 0 || self.words != words);
        self.words = words;
        self.letters = letters;
        self.fits = listed_fonts().map(|id| Arc::from(id.as_str())).chain(self.known.added.iter().map(|font| font.id.clone()))
            .map(|id| { let fit = self.fit_of(&id); (id, fit) }).collect();
    }
    fn added_font(&self, id: &str) -> Option<&AddedFont> { self.known.added.iter().find(|font| *font.id == *id) }
    fn device_family(&self, id: &str) -> Option<&DeviceFamily> { self.device_places.get(id).map(|&at| &*self.known.device[at]) }
    fn device_family_of(&self, font: &FontDescriptor) -> Option<&DeviceFamily> {
        let names = font.families.iter().chain(&font.postscript).filter(|_| font.catalog.is_none());
        names.map(|name| squeezed(name)).find_map(|name| self.device_family(&name))
    }
    fn device_families(&self, language: UiLanguage) -> Vec<&DeviceFamily> {
        let mut families: Vec<_> = self.known.device.iter().map(|family| &**family).collect();
        families.sort_by_cached_key(|family| search::normalize(family.name(language)));
        families
    }
    fn covers(&self, id: &str, letter: char) -> bool {
        let one = |letters: &Letters| {
            letters.contains(letter) || {
                let mut parts = letter.nfd();
                parts.clone().nth(1).is_some() && parts.all(|part| letters.contains(part))
            }
        };
        let library = library();
        if let Some(family) = self.device_family(id) { return family.letters.as_ref().is_none_or(one); }
        match (self.added_font(id), library.font(id)) {
            (Some(added), _) => one(&added.letters),
            (None, Some(font)) => one(library.letters(&font.faces[0])) || id == MENU_FONT && self.covers(LATIN_OF_MENU_FONT, letter),
            (None, None) => false,
        }
    }
    fn fit_of(&self, id: &str) -> FontFit {
        let covered = self.letters.iter().filter(|letter| self.covers(id, **letter)).count();
        if covered == self.letters.len() { FontFit::All } else if covered > 0 { FontFit::Some } else { FontFit::Nothing }
    }
    fn fit(&self, id: &str) -> FontFit {
        if self.device_family(id).is_some() { return self.fit_of(id); }
        self.fits.get(id).copied().unwrap_or(FontFit::All)
    }

    pub fn known(&self, id: &str) -> bool { self.added_font(id).is_some() || self.device_family(id).is_some() || library().font(id).is_some() }
    pub fn name(&self, id: &str, language: UiLanguage) -> Arc<str> {
        if let Some(family) = self.device_family(id) { return family.name(language).clone(); }
        if let Some(added) = self.added_font(id) { return added.name.clone(); }
        let Some(font) = library().font(id) else { return id.into() };
        let tag = if language == UiLanguage::TraditionalChinese { UiLanguage::SimplifiedChinese.tag() } else { language.tag() };
        font.local.get(tag).unwrap_or(&font.name).as_str().into()
    }
    pub fn groups(&self, memory: &FontMemory, language: UiLanguage) -> Vec<(FontGroup, GroupStart)> {
        let own = FontGroup::of_language(language);
        let start = |group: FontGroup, first: bool, broken: GroupStart| (group, if first { broken } else { GroupStart::Joined });
        let mut groups: Vec<_> = [
            (FontGroup::Recent, memory.listed().iter().any(|pick| self.known(&pick.font))),
            (FontGroup::Own, !self.known.added.is_empty()),
        ].into_iter().filter_map(|(group, shown)| shown.then_some((group, GroupStart::Joined))).collect();
        groups.extend(own.map(|group| (group, GroupStart::Joined)));
        let styles = if own.is_some() { GroupStart::Latin } else if groups.is_empty() { GroupStart::Joined } else { GroupStart::Line };
        groups.extend(FontGroup::STYLES.into_iter().enumerate().map(|(index, group)| start(group, index == 0, styles)));
        groups.extend(FontGroup::SCRIPTS.into_iter().filter(|group| Some(*group) != own).enumerate().map(|(index, group)| start(group, index == 0, GroupStart::Line)));
        if self.known.device_asks || !self.known.device.is_empty() { groups.push((FontGroup::Device, GroupStart::Line)); }
        groups
    }
    pub fn count(&self, group: FontGroup, memory: &FontMemory) -> usize {
        match group {
            FontGroup::Recent => memory.listed().iter().filter(|pick| self.known(&pick.font)).count(),
            FontGroup::Own => self.known.added.len(),
            FontGroup::Device => self.known.device.len(),
            _ => group.library_fonts().len(),
        }
    }
    pub fn rows(&self, group: FontGroup, memory: &FontMemory, language: UiLanguage) -> Vec<FontRow> {
        let row = |pick: FontPick| self.row(pick.seen_in(Some(group)), None, memory, language);
        match group {
            FontGroup::Recent => memory.listed().into_iter().filter(|pick| self.known(&pick.font)).map(row).collect(),
            FontGroup::Own => {
                let mut rows: Vec<_> = self.known.added.iter().map(|font| row(FontPick::plain(font.id.clone()))).collect();
                rows.sort_by_cached_key(|row| search::normalize(&row.name));
                rows
            }
            FontGroup::Device => self.device_families(language).into_iter().map(|family| row(FontPick::plain(family.id.clone()))).collect(),
            _ => {
                let (whole, partly): (Vec<_>, Vec<_>) = group.library_fonts().iter().partition(|id| self.fit(id) == FontFit::All);
                whole.into_iter().chain(partly).map(|id| row(FontPick::plain(id.as_str()))).collect()
            }
        }
    }
    fn row(&self, preview: FontPreview, like: Option<Arc<str>>, memory: &FontMemory, language: UiLanguage) -> FontRow {
        let sampled = self.sampled(&preview);
        let pick = preview.pick;
        let like = like.or_else(|| library().find(pick.like.as_ref()?, Stated::default())?.stand_in.map(|row| row.original.as_str().into()));
        let fit = match self.fit(&pick.font) {
            FontFit::Some => Some(FontNote::Missing),
            FontFit::All | FontFit::Nothing => sampled.then_some(FontNote::Sample),
        };
        FontRow {
            name: self.name(&pick.font, language), favorite: memory.is_favorite(&pick.font),
            note: like.map(FontNote::Like).or(fit.filter(|_| self.words.typed)), pick,
        }
    }
    pub fn sampled(&self, preview: &FontPreview) -> bool {
        self.fit(&preview.pick.font) == FontFit::Nothing || self.native_words(preview).is_some_and(|native| {
            let theirs = script_of(&self.words.text);
            theirs.is_none() || !self.words.typed && theirs != script_of(&native)
        })
    }
    fn native_words(&self, preview: &FontPreview) -> Option<Arc<str>> {
        let font = &*preview.pick.font;
        if library().font(font).is_some() {
            let group = preview.script.or_else(|| FontGroup::first_listing(font));
            return group.filter(|group| FontGroup::SCRIPTS.contains(group)).map(|group| self.words_from(group, font));
        }
        let is_read = self.device_family(font).is_none_or(|family| family.letters.is_some());
        self.names(font).filter(|name| script_of(name).is_some()).find(|name| self.writes(font, name))
            .or_else(|| self.script_sample(font).filter(|_| is_read)).map(Arc::from)
    }
    fn script_sample(&self, font: &str) -> Option<&'static str> {
        let written = |samples: &[&'static str]| samples.iter().copied().find(|sample| self.writes(font, sample));
        written(&EAST_ASIAN_SAMPLES).filter(|_| !self.writes(font, OTHER_SAMPLES[0]))
            .or_else(|| written(&OTHER_SAMPLES).filter(|_| !self.covers(font, 'Ж')))
    }
    fn words_from(&self, group: FontGroup, font: &str) -> Arc<str> {
        group.samples(font).iter().find(|sample| self.writes(font, sample)).map_or_else(|| self.name(font, UiLanguage::English), |sample| (*sample).into())
    }
    fn writes(&self, font: &str, words: &str) -> bool { words.chars().all(|letter| letter == ' ' || self.covers(font, letter)) }
    fn names(&self, font: &str) -> impl Iterator<Item = &str> {
        self.device_family(font).into_iter().flat_map(DeviceFamily::names).chain(self.added_font(font).map(|added| &*added.name))
    }

    pub fn search(&self, query: &str, memory: &FontMemory, l: &Localizer) -> Vec<FontRow> {
        let needle = squeezed(query);
        if needle.is_empty() { return Vec::new(); }
        let score = |name: &str| {
            let name = squeezed(name);
            if name == needle { Some(0) } else if name.starts_with(&needle) { Some(2) } else { name.contains(&needle).then_some(4) }
        };
        let mut found: Vec<(u32, FontPick, Option<Arc<str>>)> = Vec::new();
        let mut places: HashMap<Arc<str>, usize> = HashMap::new();
        let mut put = |rank: u32, pick: FontPick, like: Option<Arc<str>>| match places.get(&pick.font) {
            Some(&at) if rank < found[at].0 => found[at] = (rank, pick, like),
            Some(_) => {}
            None => { places.insert(pick.font.clone(), found.len()); found.push((rank, pick, like)); }
        };
        let listed = |id: &str| listed_fonts().any(|known| known == id);
        for font in listed_fonts().filter_map(|id| library().font(id)) {
            let faces = font.faces.iter().flat_map(|face| [&face.family, &face.full, &face.postscript]);
            let names = [&font.name].into_iter().chain(font.local.values()).chain(&font.also).chain(faces);
            if let Some(rank) = names.filter_map(|name| score(name)).min() { put(rank, FontPick::plain(font.id.as_str()), None); }
        }
        for font in self.known.added.iter() {
            if let Some(rank) = score(&font.name) { put(rank, FontPick::plain(font.id.clone()), None); }
        }
        for family in self.device_families(l.language()) {
            if let Some(rank) = family.names().filter_map(score).min() { put(rank, FontPick::plain(family.id.clone()), None); }
        }
        if needle.chars().nth(1).is_some() {
            if let Some(answer) = library().find(query, Stated::default())
                && listed(&answer.font.id) && answer.stand_in.is_none_or(|row| row.fit >= CLOSE_ENOUGH)
            {
                put(1, FontPick { font: answer.font.id.as_str().into(), like: Some(query.trim().into()) }, answer.stand_in.map(|row| row.original.as_str().into()));
            }
            for row in library().stand_ins().iter().filter(|row| row.fit >= CLOSE_ENOUGH && listed(&row.family)) {
                if let Some(rank) = row.names.iter().chain([&row.original]).filter_map(|name| score(name)).min() {
                    let original: Arc<str> = row.original.as_str().into();
                    put(rank + 1, FontPick { font: row.family.as_str().into(), like: Some(original.clone()) }, Some(original));
                }
            }
            let japanese = l.language() != UiLanguage::Japanese
                && needle.chars().any(|ch| matches!(u32::from(ch), 0x3041..=0x309F | 0x3400..=0x4DBF | 0x4E00..=0x9FFF));
            let catalogs = [l, &Localizer::shared(UiLanguage::Japanese)];
            let catalogs = if japanese { &catalogs[..] } else { &catalogs[..1] };
            for group in FontGroup::STYLES.into_iter().chain(FontGroup::SCRIPTS) {
                let named = catalogs.iter().any(|catalog| {
                    let words = group.also_called().map(|id| catalog.text(id));
                    [catalog.text(group.label())].into_iter().chain(words)
                        .any(|names| names.split([',', '、']).any(|name| squeezed(name).starts_with(&needle)))
                });
                if named { for id in group.library_fonts() { put(6 + group as u32, FontPick::plain(id.as_str()), None); } }
            }
        }
        found.sort_by_key(|(rank, _, _)| *rank);
        found.into_iter().map(|(_, pick, like)| self.row(pick.seen_in(None), like, memory, l.language())).collect()
    }

    pub fn place(&self, current: Option<&str>, memory: &FontMemory, language: UiLanguage) -> FontGroup {
        let current = current.filter(|id| self.known(id)).unwrap_or_else(|| first_font(language));
        let lacking: String = self.words.letters().into_iter().filter(|letter| !self.covers(current, *letter)).collect();
        let holds = |group: FontGroup| group.lists(current);
        FontGroup::of_script(&lacking, self.words.language.as_deref(), language).filter(|_| self.words.typed)
            .or_else(|| memory.groups.get(current).copied().filter(|group| holds(*group)))
            .or_else(|| self.added_font(current).map(|_| FontGroup::Own))
            .or_else(|| self.device_family(current).map(|_| FontGroup::Device))
            .or_else(|| FontGroup::of_language(language).into_iter().chain(FontGroup::STYLES).chain(FontGroup::SCRIPTS).find(|group| holds(*group)))
            .unwrap_or(FontGroup::Comic)
    }

    pub fn starting(&self, memory: &FontMemory, language: UiLanguage) -> FontPick {
        memory.recent.iter().find(|pick| self.known(&pick.font)).cloned().unwrap_or_else(|| FontPick::plain(first_font(language)))
    }

    pub fn worn(&self, font: &FontDescriptor) -> Option<Arc<str>> {
        font.catalog.clone().filter(|id| self.known(id))
            .or_else(|| self.known.added.iter().find(|added| added.descriptor.digest == font.digest).map(|added| added.id.clone()))
            .or_else(|| self.device_family_of(font).map(|family| family.id.clone()))
    }
    fn own_name(&self, id: &str) -> Option<Arc<str>> {
        self.names(id).chain(EAST_ASIAN_SAMPLES).chain(OTHER_SAMPLES).find(|words| self.writes(id, words)).map(Arc::from).or_else(|| {
            let letters = self.device_family(id).and_then(|family| family.letters.as_ref()).or_else(|| self.added_font(id).map(|added| &added.letters));
            let first = |shown: fn(&char) -> bool| letters.iter().flat_map(|letters| letters.iter()).filter(shown).take(SHORT_SAMPLE).collect::<String>();
            let samples = [first(|letter| letter.is_alphabetic() && !is_combining_mark(*letter)), first(|letter| !letter.is_whitespace() && !letter.is_control())];
            samples.into_iter().find(|sample| !sample.is_empty()).map(Arc::from)
        })
    }
    pub fn sample(&self, preview: &FontPreview) -> Option<Arc<Story>> {
        let FontPreview { pick, script } = preview;
        if !self.sampled(preview) { return self.story(pick, &self.words.text, self.words.language.clone()); }
        if script.is_none() && library().font(&pick.font).is_some() { return None; }
        self.story(pick, &self.native_words(preview).or_else(|| self.own_name(&pick.font))?, None)
    }
    pub(crate) fn story(&self, pick: &FontPick, text: &str, language: Option<Arc<str>>) -> Option<Arc<Story>> {
        let (mut chars, mut fonts) = self.words.look.clone().map_or_else(|| (CharStyle::new(0), Vec::new()), |(look, font)| (look, vec![font]));
        self.dress(pick, &mut chars, &mut fonts);
        let font = fonts.get(chars.face as usize)?.clone();
        let chars = CharStyle { face: 0, size: Some(SAMPLE_SIZE), language, case: self.words.case, ..chars };
        Story::plain(&text.nfc().collect::<String>(), font, chars, ParagraphStyle::default(), WritingMode::HorizontalTb).ok().map(Arc::new)
    }

    pub fn dress(&self, pick: &FontPick, chars: &mut CharStyle, fonts: &mut Vec<FontDescriptor>) {
        let worn = fonts.get(drawn_by(chars) as usize).and_then(|font| self.worn(font));
        let accepted = chars.stand_in.as_ref().is_some_and(|stand_in| stand_in.face != chars.face);
        if worn.as_ref() == Some(&pick.font) && (pick.like.is_none() || accepted) { return; }
        let was = fonts.get(chars.face as usize);
        let carried = Style {
            weight: match was.filter(|font| self.has_weights(font)) {
                Some(font) => wished(chars, *b"wght").or(font.weight).unwrap_or(REGULAR) as f32,
                None => if chars.synthesis.unwrap_or(0) & BOLD != 0 { HEAVY } else { REGULAR as f32 },
            },
            italic: was.is_some_and(slanted) || chars.synthesis.unwrap_or(0) & ITALIC != 0,
            ..Style::default()
        };
        let (mut descriptor, mut axes, mut synthesis, mut liking) = (None, Vec::new(), 0, None);
        if let Some(added) = self.added_font(&pick.font) {
            descriptor = Some(added.descriptor.clone());
        } else if let Some(family) = self.device_family(&pick.font) {
            let (font, set, marked) = family.drawn(carried.weight, carried.italic);
            (descriptor, axes, synthesis) = (Some(font), set, marked);
        } else if let Some(font) = library().font(&pick.font) {
            let found = pick.like.as_ref().and_then(|name| library().find(name, Stated::default())).filter(|found| found.font.id == font.id);
            let drawn = found.as_ref().map_or_else(|| font.drawn(&carried), |found| found.drawn());
            descriptor = Some(described(&font.id, &font.name, drawn.face));
            synthesis = marks(drawn.thicken, drawn.lean);
            axes = axes_of(&drawn);
            liking = found.map(|found| stand_in(0, &found, &drawn));
        }
        let Some(descriptor) = descriptor else { return };
        chars.face = place(fonts, descriptor);
        chars.synthesis = (synthesis != 0).then_some(synthesis);
        chars.axes = (!axes.is_empty()).then(|| axes.into());
        chars.stand_in = liking.map(|row| StandIn { face: chars.face, size_ratio: 1., ..row }).filter(|own| own.width_ratio != 1. || own.language.is_some() || own.case.is_some() || !own.features.is_empty()).map(Box::new);
    }
    pub fn emphasis(&self, chars: &CharStyle, fonts: &[FontDescriptor]) -> Emphasis {
        let Some(font) = fonts.get(drawn_by(chars) as usize) else { return Emphasis::default() };
        let (axes, synthesis) = drawn_with(chars);
        Emphasis {
            bold: synthesis & BOLD != 0 || self.has_weights(font) && weight(font, axes) >= LOOKS_BOLD,
            italic: synthesis & ITALIC != 0 || self.has_italics(font) && slanted(font),
        }
    }
    pub fn emphasize(&self, change: &dyn Fn(Emphasis) -> Emphasis, chars: &mut CharStyle, fonts: &mut Vec<FontDescriptor>) {
        let was = self.emphasis(chars, fonts);
        let Emphasis { bold, italic } = change(was);
        let Some(font) = fonts.get(drawn_by(chars) as usize).cloned() else { return };
        let (axes, _) = drawn_with(chars);
        let (thick, lean) = (bold && !self.has_weights(&font), italic && !self.has_italics(&font));
        let weight = if bold == was.bold && self.has_weights(&font) { weight(&font, axes) as f32 } else if bold { HEAVY } else { REGULAR as f32 };
        let worn = self.worn(&font);
        let (descriptor, axes, synthesis) = match worn.as_deref().and_then(|id| library().font(id)) {
            Some(known) => {
                let axes = axes.iter().filter(|(tag, _)| tag.0 != *b"wght").filter_map(|(tag, value)| Some((std::str::from_utf8(&tag.0).ok()?.to_owned(), *value))).collect();
                let drawn = known.drawn(&Style { weight, italic, axes, ..Style::default() });
                (described(&known.id, &known.name, drawn.face), axes_of(&drawn), marks(thick || drawn.thicken, lean || drawn.lean))
            }
            None => match worn.and_then(|id| self.device_family(&id)) {
                Some(family) => family.drawn(weight, italic),
                None => (font, axes.to_vec(), marks(thick, lean)),
            },
        };
        let (own, face) = (chars.stand_in.as_ref().is_none_or(|stand_in| stand_in.face == chars.face), place(fonts, descriptor));
        if let Some(stand_in) = &mut chars.stand_in { (stand_in.face, stand_in.axes, stand_in.synthesis) = (face, axes.clone().into(), synthesis); }
        if own { (chars.face, chars.axes, chars.synthesis) = (face, (!axes.is_empty()).then(|| axes.into()), (synthesis != 0).then_some(synthesis)); }
    }
    fn has_weights(&self, font: &FontDescriptor) -> bool {
        self.chooses(font, |face| face.axes.contains_key("wght"), |face| f32::from(face.weight)) || self.device_family_of(font).is_some_and(DeviceFamily::has_weights)
    }
    fn has_italics(&self, font: &FontDescriptor) -> bool {
        self.chooses(font, |_| false, |face| f32::from(u8::from(face.italic))) || self.device_family_of(font).is_some_and(DeviceFamily::has_italics)
    }
    fn chooses(&self, font: &FontDescriptor, varies: fn(&Face) -> bool, of: fn(&Face) -> f32) -> bool {
        font.catalog.as_deref().and_then(|id| library().font(id))
            .is_some_and(|font| font.faces.iter().any(|face| varies(face) || of(face) != of(&font.faces[0])))
    }
}

pub(crate) fn drawn_by(chars: &CharStyle) -> u64 { chars.stand_in.as_ref().map_or(chars.face, |stand_in| stand_in.face) }
fn drawn_with(chars: &CharStyle) -> (&[(Tag4, f32)], u8) {
    chars.stand_in.as_ref().map_or_else(|| (chars.axes.as_deref().unwrap_or_default(), chars.synthesis.unwrap_or(0)), |stand_in| (&stand_in.axes, stand_in.synthesis))
}
fn weight(font: &FontDescriptor, axes: &[(Tag4, f32)]) -> f64 {
    axes.iter().find(|(tag, _)| tag.0 == *b"wght").map(|(_, value)| f64::from(*value)).or(font.weight).unwrap_or(REGULAR)
}
pub(crate) fn slanted(font: &FontDescriptor) -> bool { matches!(font.slant, Some(FontSlant::Italic | FontSlant::Oblique(_))) }
pub(crate) fn marks(thick: bool, lean: bool) -> u8 { (if thick { BOLD } else { 0 }) | if lean { ITALIC } else { 0 } }
pub(crate) fn axes_of(drawn: &Drawn) -> Vec<(Tag4, f32)> {
    drawn.axes.iter().filter_map(|(tag, value)| Some((Tag4(tag.as_bytes().try_into().ok()?), *value))).collect()
}
pub(crate) fn place(fonts: &mut Vec<FontDescriptor>, descriptor: FontDescriptor) -> u64 {
    fonts.iter().position(|font| *font == descriptor).unwrap_or_else(|| { fonts.push(descriptor); fonts.len() - 1 }) as u64
}

fn wished(chars: &CharStyle, tag: [u8; 4]) -> Option<f64> {
    chars.axes.as_ref()?.iter().find(|(known, _)| known.0 == tag).map(|(_, value)| f64::from(*value))
}

pub(crate) fn described(id: &str, name: &str, face: &Face) -> FontDescriptor {
    let text = |text: &str| (!text.is_empty()).then(|| Arc::from(text));
    FontDescriptor {
        families: [name, &face.family].into_iter().map(Arc::from).take(if name == face.family { 1 } else { 2 }).collect(),
        subfamily: text(&face.style), postscript: text(&face.postscript), version: text(&face.version),
        weight: Some(face.weight.into()), width: Some(f64::from(face.width) / 100.),
        slant: Some(if face.italic { FontSlant::Italic } else { FontSlant::Upright }),
        face: Some(0), digest: Some(face.sha256), catalog: Some(id.into()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupStart { Joined, Line, Latin }

pub(crate) fn listed_fonts() -> impl Iterator<Item = &'static String> {
    FontGroup::STYLES.into_iter().chain(FontGroup::SCRIPTS).flat_map(FontGroup::library_fonts)
}

pub(crate) fn squeezed(name: &str) -> String {
    search::normalize(name)
        .chars()
        .filter(|letter| !letter.is_whitespace() && !matches!(letter, '-' | '_'))
        .map(|letter| match letter {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(u32::from(letter) - 0x60).unwrap_or(letter),
            _ => letter,
        })
        .collect()
}

fn first_font(language: UiLanguage) -> &'static str {
    match language {
        UiLanguage::Russian => "comic-relief",
        UiLanguage::Vietnamese => "pangolin",
        UiLanguage::Japanese => "shippori-antique",
        UiLanguage::Korean => "nanum-gothic",
        UiLanguage::SimplifiedChinese | UiLanguage::TraditionalChinese => "lxgw-marker-gothic",
        UiLanguage::Thai => "itim",
        _ => "comic-neue",
    }
}

pub fn ready_made_words(font: &str) -> Arc<str> { FontShelf::default().words_from(FontGroup::first_listing(font).unwrap_or(FontGroup::Comic), font) }

#[cfg(test)]
#[path = "fonts_tests.rs"]
pub(crate) mod tests;
