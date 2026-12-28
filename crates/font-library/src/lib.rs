mod names;

use skrifa::{FontRef, MetadataProvider, string::StringId};
use std::collections::BTreeMap;
use std::sync::LazyLock;

pub use names::{Drawn, Found, StandIn, Stated, Style, stated_by};

use serde::{Deserialize, Deserializer, de::Error};
use sha2::{Digest, Sha256};

static LIBRARY: LazyLock<Library> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/library.json")).expect("the bundled font list is valid")
});

pub fn library() -> &'static Library {
    &LIBRARY
}

pub fn family_names(font: &[u8], index: u32) -> Vec<(String, String)> {
    let Ok(font) = FontRef::from_index(font, index) else { return Vec::new() };
    let stated = |id: StringId| {
        let mut names: Vec<(String, String)> = Vec::new();
        for name in font.localized_strings(id) {
            let (language, text) = (name.language().unwrap_or("en"), name.chars().collect::<String>());
            let readable = !text.trim().is_empty() && !text.contains(['\u{0}', char::REPLACEMENT_CHARACTER]);
            if readable && names.iter().all(|(known, _)| known != language) {
                names.push((language.into(), text));
            }
        }
        names
    };
    let whole = stated(StringId::TYPOGRAPHIC_FAMILY_NAME);
    if whole.is_empty() { stated(StringId::FAMILY_NAME) } else { whole }
}

#[derive(Debug, Deserialize)]
pub struct Library {
    pub groups: Vec<(String, Vec<String>)>,
    letters: Vec<Letters>,
    pub fonts: Vec<Font>,
}

impl Library {
    pub fn font(&self, id: &str) -> Option<&Font> {
        self.fonts.iter().find(|font| font.id == id)
    }

    pub fn letters(&self, face: &Face) -> &Letters {
        &self.letters[face.letters]
    }

    pub fn unpack(&self, file: &[u8]) -> Result<Vec<u8>, UnpackError> {
        let sha256 = Sha256::digest(file);
        let mut packed = self.fonts.iter().flat_map(|font| &font.faces).filter_map(|face| face.packed.as_ref());
        if !packed.any(|packed| packed.sha256 == *sha256) {
            return Err(UnpackError::UnknownFile);
        }
        wuff::decompress_woff2(file).map_err(|_| UnpackError::Damaged)
    }
}

#[derive(Debug, Deserialize)]
pub struct Font {
    pub id: String,
    pub name: String,
    pub local: BTreeMap<String, String>,
    pub also: Vec<String>,
    pub faces: Vec<Face>,
}

#[derive(Debug, Deserialize)]
pub struct Face {
    pub family: String,
    pub style: String,
    pub full: String,
    pub postscript: String,
    pub version: String,
    pub weight: u16,
    pub width: f32,
    pub slant: f32,
    pub italic: bool,
    pub vertical: bool,
    pub axes: BTreeMap<String, [f32; 3]>,
    pub instances: Vec<Instance>,
    letters: usize,
    pub bytes: usize,
    #[serde(deserialize_with = "sha256")]
    pub sha256: [u8; 32],
    pub packed: Option<Packed>,
}

#[derive(Debug, Deserialize)]
pub struct Instance {
    pub style: String,
    pub postscript: String,
    pub axes: BTreeMap<String, f32>,
}

#[derive(Debug, Deserialize)]
pub struct Packed {
    pub file: String,
    pub bytes: usize,
    #[serde(deserialize_with = "sha256")]
    pub sha256: [u8; 32],
}

#[derive(Debug, PartialEq, Eq)]
pub enum UnpackError {
    UnknownFile,
    Damaged,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(try_from = "String")]
pub struct Letters(Vec<(u32, u32)>);

impl FromIterator<char> for Letters {
    fn from_iter<T: IntoIterator<Item = char>>(letters: T) -> Self {
        let mut codes: Vec<u32> = letters.into_iter().map(u32::from).collect();
        codes.sort_unstable();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for code in codes {
            match runs.last_mut() {
                Some((_, last)) if code <= *last + 1 => *last = code,
                _ => runs.push((code, code)),
            }
        }
        Self(runs)
    }
}

impl Letters {
    pub fn of(font: &[u8], index: u32) -> Option<Self> {
        let font = FontRef::from_index(font, index).ok()?;
        Some(font.charmap().mappings().filter_map(|(code, _)| char::from_u32(code)).collect())
    }

    pub fn contains(&self, letter: char) -> bool {
        let code = letter as u32;
        let next = self.0.partition_point(|&(first, _)| first <= code);
        next > 0 && code <= self.0[next - 1].1
    }

    pub fn iter(&self) -> impl Iterator<Item = char> {
        self.0.iter().flat_map(|&(first, last)| (first..=last).filter_map(char::from_u32))
    }
}

impl TryFrom<String> for Letters {
    type Error = std::num::ParseIntError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let mut next = 0;
        text.split(' ')
            .map(|run| {
                let (gap, length) = run.split_once('-').unwrap_or((run, "0"));
                let first = next + u32::from_str_radix(gap, 16)?;
                let last = first + u32::from_str_radix(length, 16)?;
                next = last + 1;
                Ok((first, last))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

fn sha256<'de, D: Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
    let text = <&str>::deserialize(deserializer)?;
    let mut bytes = [0; 32];
    if text.len() != 64 {
        return Err(D::Error::custom("a SHA-256 has 64 digits"));
    }
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).map_err(D::Error::custom)?;
    }
    Ok(bytes)
}
