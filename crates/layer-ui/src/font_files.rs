use crate::{device_fonts::{DeviceFace, DeviceFonts}, fonts::{AddedFont, FontGroup, KnownFonts, described}};
use font_library::{Letters, Packed, library};
use sha2::{Digest, Sha256};
use layer_core::authored::text::{FamilyClass, FontSlant, Tag4};
use layer_text::{AssetTicket, AxisRange, Candidate, Candidates, FaceKey, FontDataSource, FontOrigin, FontSource, Load, Query, analyze::is_emoji_by_itself, describe_font, fonts::is_nerd_font_icon_pua};
use unicode_normalization::UnicodeNormalization;
use std::{collections::{HashMap, HashSet, VecDeque}, sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError}};

const HELD_BYTES: usize = 64 << 20;
const MENU_FONT: &str = "noto-sans-cjk";
pub const EAST_ASIAN_FONT_FILE: &str = "interface/NotoSansCJK-VF-Subset.otf";
const HELPERS: [&str; 17] = [
    MENU_FONT, "open-sans", "arimo", "noto-kufi-arabic", "sarabun", "shippori-antique", "zen-old-mincho", "mantou-sans",
    "lxgw-wenkai-gb-lite", "lxgw-marker-gothic", "noto-sans-symbols", "noto-sans-symbols-2", "noto-sans-runic", "noto-color-emoji",
    "symbols-nerd-font", "symbols-nerd-font-ofl", "symbols-nerd-font-cc-by",
];

struct Listed { candidate: Candidate, letters: &'static Letters, packed: Option<&'static Packed>, helper: bool }

static LISTED: LazyLock<Vec<Listed>> = LazyLock::new(|| {
    library().fonts.iter().flat_map(|font| font.faces.iter().map(move |face| (font, face))).enumerate().map(|(at, (font, face))| {
        let letters = library().letters(face);
        let scripts = [('A', b"Latn"), ('Б', b"Cyrl"), ('Ω', b"Grek"), ('ب', b"Arab"), ('ก', b"Thai"), ('あ', b"Hira"), ('ア', b"Kana"), ('中', b"Hani"), ('한', b"Hang")];
        let is_color = font.id == "noto-color-emoji";
        let is_icon_font = font.id.starts_with("symbols-nerd-font");
        Listed {
            candidate: Candidate {
                key: FaceKey(at as u64 + 1), descriptor: described(&font.id, &font.name, face),
                axes: face.axes.iter().filter_map(|(tag, &[min, default, max])| Some(AxisRange { tag: Tag4(tag.as_bytes().try_into().ok()?), min, default, max })).collect(),
                scripts: scripts.into_iter().filter(|(letter, _)| letters.contains(*letter)).map(|(_, script)| Tag4(*script)).collect(),
                languages: Vec::new(), origin: FontOrigin::Library, catalog_order: at as u32,
                family_class: if is_color { FamilyClass::Emoji } else if is_icon_font { FamilyClass::Symbol } else { FamilyClass::Unknown },
                is_color, is_icon_font, is_menu_font: font.id == MENU_FONT, fetchable: face.packed.is_some(),
            },
            letters, packed: face.packed.as_ref(), helper: HELPERS.contains(&font.id.as_str()),
        }
    }).collect()
});

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FontPlace { Packaged(String), Own([u8; 32]), Device { file: Arc<str>, face: Option<u32>, postscript: Option<Arc<str>> } }

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontFile { key: FaceKey, pub place: FontPlace }

pub struct FontData { bytes: Arc<[u8]>, face: u32, digest: Option<[u8; 32]>, letters: Option<Letters> }

impl From<Arc<[u8]>> for FontData {
    fn from(bytes: Arc<[u8]>) -> Self { Self { bytes, face: 0, digest: None, letters: None } }
}
impl From<Vec<u8>> for FontData {
    fn from(bytes: Vec<u8>) -> Self { Arc::<[u8]>::from(bytes).into() }
}

impl FontData {
    pub fn of_device(bytes: Vec<u8>, digest: [u8; 32], place: &FontPlace) -> Option<Self> {
        let FontPlace::Device { face, postscript, .. } = place else { return None };
        let bytes: Arc<[u8]> = bytes.into();
        let face = face.or_else(|| {
            let mut faces = (0..).map_while(|index| describe_font(bytes.clone(), index, None, None, FontOrigin::Device));
            faces.position(|face| face.descriptor.postscript == *postscript).map(|index| index as u32)
        }).unwrap_or_default();
        Some(Self { letters: Some(Letters::of(&bytes, face)?), bytes, face, digest: Some(digest) })
    }
}

impl Listed {
    fn id(&self) -> &str { self.candidate.descriptor.catalog.as_deref().unwrap_or_default() }
    fn helper_place(&self) -> (usize, bool) {
        let helper = HELPERS.iter().position(|helper| *helper == self.id()).unwrap_or(HELPERS.len());
        (helper, !FontGroup::Plain.library_fonts().iter().any(|plain| plain == self.id()))
    }
    fn file(&self) -> String { self.packed.map_or_else(|| EAST_ASIAN_FONT_FILE.into(), |packed| format!("fonts/{}", packed.file)) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterfaceFont { pub file: String, pub is_color: bool }

pub fn interface_font(letter: char, is_emoji: bool) -> Option<InterfaceFont> {
    let is_emoji = is_emoji || is_emoji_by_itself(letter);
    let suits = |listed: &&Listed| {
        let font = &listed.candidate.descriptor;
        let distance = font.weight.map_or(0, |weight| (weight - 400.).abs() as u32);
        (listed.candidate.is_color != is_emoji, listed.helper_place(), font.slant != Some(FontSlant::Upright), distance)
    };
    LISTED.iter().filter(|listed| listed.letters.contains(letter)).min_by_key(suits)
        .map(|listed| InterfaceFont { file: listed.file(), is_color: listed.candidate.is_color })
}

pub fn unpack_font(file: Vec<u8>) -> Result<Vec<u8>, String> { library().unpack(&file).map_err(|error| format!("{error:?}")) }
pub fn font_digest(file: Vec<u8>) -> Result<Vec<u8>, String> { Ok(Sha256::digest(file).to_vec()) }

#[derive(Default)]
struct Shelf {
    held: HashMap<FaceKey, (FontData, u64)>,
    missing: HashSet<FaceKey>,
    wanted: VecDeque<FaceKey>,
    wanted_by_rows: VecDeque<FaceKey>,
    fetching: Option<FaceKey>,
    own: Vec<Candidate>,
    added: Arc<[AddedFont]>,
    device: DeviceFonts,
    device_asks: bool,
    clock: u64,
    last_arrival: u64,
    dropped: bool,
    unread: bool,
}

impl Shelf {
    fn own(&self, key: FaceKey) -> Option<&Candidate> { self.own.get(key.0.checked_sub(OWN)? as usize) }
    fn lacks(&self, key: FaceKey) -> bool { !self.held.contains_key(&key) && !self.missing.contains(&key) && self.fetching != Some(key) }
    fn hold(&mut self, key: FaceKey, font: FontData) {
        self.clock += 1;
        self.held.insert(key, (font, self.clock));
        let in_use_since = std::mem::replace(&mut self.last_arrival, self.clock);
        while self.held.values().map(|(font, _)| font.bytes.len()).sum::<usize>() > HELD_BYTES {
            let unused = self.held.iter().filter(|(_, (_, used))| *used < in_use_since);
            let Some(oldest) = unused.min_by_key(|(_, (_, used))| *used).map(|(&key, _)| key) else { return };
            self.held.remove(&oldest);
            self.dropped = true;
        }
    }
}

struct LastResort { file: &'static [u8], candidate: Candidate, letters: Letters }

pub struct LibraryFonts { menu: Option<&'static [u8]>, last_resort: Option<LastResort>, shelf: Mutex<Shelf> }

impl LibraryFonts {
    pub fn new(menu: &'static [u8]) -> Self { Self { menu: Some(menu), ..Self::with_packaged_menu_font() } }
    pub fn with_packaged_menu_font() -> Self { Self { menu: None, last_resort: None, shelf: Mutex::default() } }
    pub fn with_last_resort(self, file: &'static [u8]) -> Self {
        let read = describe_font(file, 0, None, None, FontOrigin::Library).zip(Letters::of(file, 0));
        Self { last_resort: read.map(|(candidate, letters)| LastResort { file, candidate: Candidate { key: LAST_RESORT, ..candidate }, letters }), ..self }
    }
    fn shelf(&self) -> MutexGuard<'_, Shelf> { self.shelf.lock().unwrap_or_else(PoisonError::into_inner) }

    pub fn expect_fonts(&self) { self.shelf().unread = true; }
    pub fn is_unread(&self) -> bool { self.shelf().unread }
    pub fn all_known(&self) { self.shelf().unread = false; }
    pub fn know_device(&self, faces: Vec<DeviceFace>) {
        let device = DeviceFonts::new(faces);
        let mut shelf = self.shelf();
        (shelf.device, shelf.device_asks) = (device, false);
    }
    pub fn offer_device(&self) { self.shelf().device_asks = true; }
    pub fn forget_rows(&self) { self.shelf().wanted_by_rows.clear(); }
    fn file_for(shelf: &Shelf, key: FaceKey) -> Option<FontFile> {
        let place = if let Some((font, file)) = shelf.device.face(key) {
            FontPlace::Device { file: file.clone(), face: font.descriptor.face.map(|face| face as u32), postscript: font.descriptor.postscript.clone() }
        } else if let Some(own) = shelf.own(key) {
            FontPlace::Own(own.descriptor.digest?)
        } else {
            FontPlace::Packaged(LISTED.get(key.0.checked_sub(1)? as usize)?.file())
        };
        Some(FontFile { key, place })
    }
    pub fn next_file(&self) -> Option<FontFile> {
        let mut shelf = self.shelf();
        if shelf.fetching.is_some() { return None; }
        let key = loop {
            let key = shelf.wanted.pop_front().or_else(|| shelf.wanted_by_rows.pop_front())?;
            if shelf.lacks(key) { break key; }
        };
        let file = Self::file_for(&shelf, key)?;
        shelf.fetching = Some(key);
        Some(file)
    }
    pub fn take_wanted_files(&self) -> Vec<FontFile> {
        let mut shelf = self.shelf();
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        let mut wanted = std::mem::take(&mut shelf.wanted);
        wanted.extend(shelf.fetching);
        for key in wanted {
            if !seen.insert(key) || shelf.held.contains_key(&key) || shelf.missing.contains(&key) {
                continue;
            }
            match Self::file_for(&shelf, key) {
                Some(file) => files.push(file),
                None => { shelf.missing.insert(key); }
            }
        }
        files
    }
    pub fn arrived(&self, file: FontFile, font: Option<FontData>) {
        let mut shelf = self.shelf();
        shelf.fetching = None;
        Self::finish_file(&mut shelf, file, font);
    }
    pub fn install_file(&self, file: FontFile, font: Option<FontData>) {
        let mut shelf = self.shelf();
        if shelf.fetching == Some(file.key) {
            shelf.fetching = None;
        }
        Self::finish_file(&mut shelf, file, font);
    }
    fn finish_file(shelf: &mut Shelf, file: FontFile, font: Option<FontData>) {
        match font {
            Some(mut font) => {
                let letters = font.letters.take();
                shelf.device.learn(file.key, letters);
                shelf.missing.remove(&file.key);
                shelf.hold(file.key, font);
            }
            None if shelf.held.contains_key(&file.key) => {}
            None => { shelf.missing.insert(file.key); }
        }
    }
    pub fn try_again(&self) {
        let mut shelf = self.shelf();
        shelf.dropped |= !shelf.missing.is_empty();
        shelf.missing.clear();
    }
    pub(crate) fn take_dropped(&self) -> bool { std::mem::take(&mut self.shelf().dropped) }

    pub fn known(&self) -> KnownFonts {
        let shelf = self.shelf();
        KnownFonts { added: shelf.added.clone(), device: shelf.device.families().clone(), device_asks: shelf.device_asks }
    }

    pub fn add(&self, bytes: Arc<[u8]>, digest: [u8; 32]) -> Option<Arc<str>> {
        let letters = Letters::of(&bytes, 0)?;
        let candidate = describe_font(bytes.clone(), 0, Some(digest), None, FontOrigin::Device)?;
        let descriptor = candidate.descriptor.clone();
        let family = descriptor.families.first()?;
        let mut shelf = self.shelf();
        let known = shelf.own.iter().position(|own| own.descriptor.digest == Some(digest));
        let key = FaceKey(OWN + known.unwrap_or(shelf.own.len()) as u64);
        if known.is_none() { shelf.own.push(Candidate { key, catalog_order: key.0 as u32, fetchable: true, ..candidate }); }
        shelf.missing.remove(&key);
        shelf.dropped = true;
        shelf.hold(key, FontData { bytes, face: 0, digest: None, letters: None });
        let id: Arc<str> = digest.iter().take(12).fold(String::from("own-"), |id, byte| format!("{id}{byte:02x}")).into();
        let style = descriptor.subfamily.as_deref().filter(|style| !["Regular", "Normal", "Roman"].contains(style) && !family.ends_with(style));
        let name = style.map_or_else(|| family.clone(), |style| format!("{family} {style}").into());
        let font = AddedFont { id: id.clone(), name, letters, descriptor };
        shelf.added = shelf.added.iter().filter(|known| known.id != id).cloned().chain([font]).collect();
        Some(id)
    }
}

const OWN: u64 = 1 << 32;
const LAST_RESORT: FaceKey = FaceKey(u64::MAX);

fn writes_sequence(letters: &Letters, sequence: &str) -> bool {
    let has = |letter| letters.contains(letter) || matches!(u32::from(letter), 0x200C | 0x200D | 0xFE00..=0xFE0F);
    sequence.nfc().all(has) || sequence.nfd().all(has)
}

pub(crate) struct RowFonts<'a>(pub &'a LibraryFonts);
impl FontSource for RowFonts<'_> {
    fn candidates(&self, query: &Query) -> Candidates {
        let mut found = self.0.candidates(query);
        found.entries.retain(|entry| entry.key != LAST_RESORT);
        found
    }
    fn load(&self, key: FaceKey) -> Load { self.0.load_or(key, |shelf| if !shelf.wanted_by_rows.contains(&key) { shelf.wanted_by_rows.push_back(key); }) }
    fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> { self.0.covers(key, sequence) }
}

impl FontSource for LibraryFonts {
    fn candidates(&self, query: &Query) -> Candidates {
        let asked = &query.descriptor;
        let same = |one: &str, other: &str| {
            let plain = |name: &str| name.chars().filter(|letter| !matches!(letter, ' ' | '-' | '_')).flat_map(char::to_lowercase).collect::<Vec<_>>();
            one == other || plain(one) == plain(other)
        };
        let named = |candidate: &Candidate| {
            let own = &candidate.descriptor;
            asked.catalog.is_some() && asked.catalog == own.catalog || asked.digest.is_some() && asked.digest == own.digest
                || asked.catalog.is_none() && (asked.postscript.as_deref().zip(own.postscript.as_deref()).is_some_and(|(asked, own)| same(asked, own))
                    || asked.families.iter().any(|asked| own.families.iter().any(|own| same(asked, own))))
        };
        let from_menu = asked.catalog.as_deref() == Some(MENU_FONT);
        let helps = |listed: &Listed| listed.helper && query.allow_fallback && !(from_menu && listed.id() == "arimo");
        let able = || LISTED.iter().filter(|listed| writes_sequence(listed.letters, &query.sequence));
        let mut entries: Vec<Candidate> = able().filter(|listed| named(&listed.candidate) || helps(listed)).map(|listed| listed.candidate.clone()).collect();
        if entries.is_empty() && query.allow_fallback && !query.sequence.chars().any(is_nerd_font_icon_pua)
            && let Some(family) = able().min_by_key(|listed| listed.helper_place()).map(Listed::id) {
            entries.extend(able().filter(|listed| listed.id() == family).map(|listed| listed.candidate.clone()));
        }
        let shelf = self.shelf();
        entries.extend(shelf.own.iter().filter(|own| named(own)).cloned());
        if asked.catalog.is_none() { entries.extend(shelf.device.named(asked).cloned()); }
        let unsure = shelf.unread && asked.catalog.is_none() && !entries.iter().any(named);
        if let Some(last) = &self.last_resort
            && query.allow_fallback && writes_sequence(&last.letters, &query.sequence) && entries.iter().all(|entry| shelf.missing.contains(&entry.key)) { entries.push(last.candidate.clone()); }
        Candidates { inventory_version: 1 + (shelf.own.len() + shelf.device.count()) as u64, pending_index: unsure.then_some(AssetTicket(0)), entries }
    }
    fn load(&self, key: FaceKey) -> Load {
        self.load_or(key, |shelf| {
            shelf.wanted.retain(|wanted| *wanted != key);
            shelf.wanted.push_front(key);
        })
    }
    fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> {
        key.0.checked_sub(1).and_then(|i| LISTED.get(i as usize)).map(|listed| writes_sequence(listed.letters, sequence))
    }
}

pub struct LoadedFonts<'a>(&'a LibraryFonts);

impl FontSource for LoadedFonts<'_> {
    fn candidates(&self, query: &Query) -> Candidates {
        Candidates { pending_index: None, ..self.0.candidates(query) }
    }
    fn load(&self, key: FaceKey) -> Load {
        match self.0.load_or(key, |_| ()) {
            Load::Pending(_) => Load::Unavailable,
            other => other,
        }
    }
    fn covers(&self, key: FaceKey, sequence: &str) -> Option<bool> { self.0.covers(key, sequence) }
}

impl LibraryFonts {
    pub fn loaded_only(&self) -> LoadedFonts<'_> { LoadedFonts(self) }
    fn load_or(&self, key: FaceKey, ask: impl FnOnce(&mut Shelf)) -> Load {
        if let Some(last) = self.last_resort.as_ref().filter(|_| key == LAST_RESORT) {
            return Load::Ready(FontDataSource::WholeFile { bytes: last.file.into(), face_index: 0, digest: None, digest_checked: false });
        }
        let mut shelf = self.shelf();
        let listed = LISTED.get(key.0 as usize - 1);
        let known = listed.map(|listed| &listed.candidate).or_else(|| shelf.own(key)).or_else(|| shelf.device.face(key).map(|(font, _)| font));
        let Some(digest) = known.map(|known| known.descriptor.digest) else { return Load::Unavailable };
        if let Some(menu) = self.menu.filter(|_| listed.is_some_and(|listed| listed.packed.is_none()) && !shelf.held.contains_key(&key)) { shelf.hold(key, menu.to_vec().into()); }
        shelf.clock += 1;
        let now = shelf.clock;
        if let Some((font, used)) = shelf.held.get_mut(&key) {
            *used = now;
            return Load::Ready(FontDataSource::WholeFile { bytes: font.bytes.clone(), face_index: font.face, digest: digest.or(font.digest), digest_checked: true });
        }
        if shelf.missing.contains(&key) { return Load::Unavailable; }
        ask(&mut shelf);
        Load::Pending(AssetTicket(key.0))
    }
}
