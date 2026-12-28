use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use crate::{Face, Font, Library, library};

static NAMES: LazyLock<Names> = LazyLock::new(|| Names::of(library()));
static GUESSES: LazyLock<Vec<(&str, StandIn)>> = LazyLock::new(|| {
    let rows = include_str!("../data/guesses.tsv").lines();
    rows.map(|line| line.split_once('\t').expect("a guess starts with its language")).map(|(language, row)| (language, StandIn::read(row))).collect()
});

const MAKERS_FIRST: [&str; 2] = ["FOT", "AOTF"];
const MAKERS_LAST: [&str; 10] = ["Pr6N", "Pr5N", "ProN", "StdN", "Pro", "Std", "ITC", "MT", "PS", "LT"];
const WEIGHTS: [(&str, f32); 37] = [
    ("hairline", 100.0),
    ("thin", 100.0),
    ("extralight", 200.0),
    ("ultralight", 200.0),
    ("light", 300.0),
    ("semilight", 350.0),
    ("demilight", 350.0),
    ("regular", 400.0),
    ("roman", 400.0),
    ("normal", 400.0),
    ("book", 400.0),
    ("medium", 500.0),
    ("semibold", 600.0),
    ("demibold", 600.0),
    ("demi", 600.0),
    ("bold", 700.0),
    ("extrabold", 800.0),
    ("ultrabold", 900.0),
    ("extra", 800.0),
    ("black", 900.0),
    ("extrablack", 900.0),
    ("heavy", 900.0),
    ("ultra", 900.0),
    ("w0", 100.0),
    ("w1", 100.0),
    ("w2", 200.0),
    ("w3", 300.0),
    ("w4", 400.0),
    ("w5", 500.0),
    ("w6", 600.0),
    ("w7", 700.0),
    ("w8", 800.0),
    ("w9", 900.0),
    ("ultrablack", 900.0),
    ("db", 600.0),
    ("eb", 800.0),
    ("ub", 900.0),
];
const LETTERS_FOR_WEIGHTS: [(&str, &str); 5] = [("L", "Light"), ("R", "Regular"), ("M", "Medium"), ("B", "Bold"), ("H", "Heavy")];
const WIDTHS: [(&str, f32); 18] = [
    ("extracondensed", 62.5),
    ("extcondensed", 62.5),
    ("extracond", 62.5),
    ("semicondensed", 87.5),
    ("semicond", 87.5),
    ("semicn", 87.5),
    ("semiexpanded", 112.5),
    ("semiextended", 112.5),
    ("condensed", 75.0),
    ("compressed", 62.5),
    ("cond", 75.0),
    ("narrow", 75.0),
    ("extended", 125.0),
    ("expanded", 125.0),
    ("extd", 125.0),
    ("ext", 125.0),
    ("wide", 125.0),
    ("cn", 75.0),
];
const SLANTS: [&str; 9] = ["italic", "italics", "oblique", "slanted", "kursiv", "ital", "ita", "it", "obl"];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stated {
    pub weight: Option<f32>,
    pub width: Option<f32>,
    pub italic: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    pub weight: f32,
    pub width: f32,
    pub italic: bool,
    pub axes: BTreeMap<String, f32>,
}

impl Default for Style {
    fn default() -> Self {
        Self { weight: 400.0, width: 100.0, italic: false, axes: BTreeMap::new() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StandIn {
    pub original: String,
    pub family: String,
    pub fit: u8,
    pub names: Vec<String>,
    pub weight: Option<f32>,
    pub weights: Vec<(f32, f32)>,
    pub width: Option<f32>,
    pub size: f32,
    pub region: Option<String>,
    pub capitals: bool,
    pub thicken: bool,
    pub features: Vec<String>,
    pub axes: BTreeMap<String, f32>,
}

impl StandIn {
    fn read(line: &str) -> Self {
        let mut fields = line.split('\t');
        let mut next = || fields.next().expect("an import row has five fields");
        let (original, family, fit, settings, names) = (next(), next(), next(), next(), next());
        let mut row = Self {
            original: original.into(),
            family: family.into(),
            fit: fit.parse().expect("the fit is a number"),
            names: names.split(" | ").map(Into::into).collect(),
            weight: None,
            weights: Vec::new(),
            width: None,
            size: 100.0,
            region: None,
            capitals: false,
            thicken: false,
            features: Vec::new(),
            axes: BTreeMap::new(),
        };
        for setting in settings.split_whitespace() {
            let (name, value) = setting.split_once('=').unwrap_or((setting, ""));
            let number = || value.parse().expect("the setting is a number");
            match name {
                "weight" => row.weight = Some(number()),
                "weights" => row.weights = value.split(',').map(|pair| {
                    let (original, ours) = pair.split_once(':').expect("a weight of the original and ours");
                    [original, ours].map(|weight| weight.parse().expect("a weight is a number")).into()
                }).collect(),
                "width" => row.width = Some(number()),
                "size" => row.size = number(),
                "region" => row.region = Some(value.into()),
                "capitals" => row.capitals = true,
                "thicken" => row.thicken = true,
                "features" => row.features = value.split(',').map(Into::into).collect(),
                axis => {
                    row.axes.insert(axis.into(), number());
                }
            }
        }
        row
    }

    fn as_heavy_as(&self, original: f32) -> f32 {
        let nearest = self.weights.iter().min_by(|one, other| (one.0 - original).abs().total_cmp(&(other.0 - original).abs()));
        nearest.map_or(original, |&(_, ours)| ours)
    }
}

#[derive(Debug)]
pub struct Found {
    pub font: &'static Font,
    pub style: Style,
    pub stand_in: Option<&'static StandIn>,
}

#[derive(Debug)]
pub struct Drawn {
    pub face: &'static Face,
    pub axes: BTreeMap<String, f32>,
    pub thicken: bool,
    pub lean: bool,
    pub stretch: f32,
}

impl Found {
    pub fn drawn(&self) -> Drawn {
        let mut drawn = self.font.drawn(&self.style);
        drawn.thicken |= self.stand_in.is_some_and(|row| row.thicken);
        drawn
    }
}

impl Font {
    pub fn drawn(&'static self, style: &Style) -> Drawn {
        let slanted = |face: &&Face| face.italic == style.italic;
        let any = self.faces.iter().any(|face| slanted(&face));
        let face = self
            .faces
            .iter()
            .filter(|face| !any || slanted(face))
            .min_by(|one, other| one.distance(style.weight).total_cmp(&other.distance(style.weight)))
            .expect("every font has a face");
        let asked = style.axes.iter().chain([(&"wght".to_owned(), &style.weight), (&"wdth".to_owned(), &style.width)]).fold(
            BTreeMap::new(),
            |mut axes, (tag, &value)| {
                if let Some(&[low, _, high]) = face.axes.get(tag) {
                    axes.entry(tag.clone()).or_insert(value.clamp(low, high));
                }
                axes
            },
        );
        Drawn {
            thicken: style.weight >= 600.0 && asked.get("wght").copied().unwrap_or(f32::from(face.weight)) < 600.0,
            lean: style.italic && !face.italic,
            stretch: if style.width == 100.0 { 1.0 } else { style.width / asked.get("wdth").copied().unwrap_or(face.width) },
            face,
            axes: asked,
        }
    }
}

impl Face {
    fn distance(&self, weight: f32) -> f32 {
        let [low, _, high] = self.axes.get("wght").copied().unwrap_or([f32::from(self.weight); 3]);
        (weight - weight.clamp(low, high)).abs()
    }
}

impl Library {
    pub fn stand_ins(&self) -> &'static [StandIn] {
        &NAMES.stand_ins
    }

    pub fn find(&self, name: &str, stated: Stated) -> Option<Found> {
        NAMES.find(name, stated)
    }

    pub fn guess(&self, name: &str, stated: Stated, language: &str) -> Found {
        let written = Written::new(name);
        let plain = written.plain();
        let of = |wanted: &'static str| GUESSES.iter().filter(move |(language, _)| *language == wanted).map(|(_, row)| row);
        let known = GUESSES.iter().map(|(known, _)| *known).find(|known| *known == language).unwrap_or("und");
        let row = of(known).find(|row| row.names.iter().any(|word| plain.contains(word.as_str()))).expect("the last guess of a language takes any name");
        let font = library().font(&row.family).expect("every guess names a bundled font");
        Found { font, style: Style::of(Some(row), stated, written.style(), BTreeMap::new()), stand_in: Some(row) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Answer {
    Family(usize),
    Face { font: usize, face: usize, instance: Option<usize> },
    StandIn(usize),
}

struct Names {
    stand_ins: Vec<StandIn>,
    whole: HashMap<String, Answer>,
    bare: HashMap<String, Answer>,
}

impl Names {
    fn of(library: &Library) -> Self {
        let stand_ins: Vec<_> = include_str!("../data/imports.tsv").lines().map(StandIn::read).collect();
        let mut names = Self { stand_ins, whole: HashMap::new(), bare: HashMap::new() };
        for (name, answer) in names.all(library) {
            let written = Written::new(&name);
            names.whole.entry(written.plain()).or_insert(answer);
            names.bare.entry(written.without_makers().plain()).or_insert(answer);
        }
        names
    }

    fn all(&self, library: &Library) -> Vec<(String, Answer)> {
        let mut all = Vec::new();
        for (index, font) in library.fonts.iter().enumerate() {
            let family = Answer::Family(index);
            all.extend([&font.name].into_iter().chain(font.local.values()).map(|name| (name.clone(), family)));
            all.extend(font.faces.iter().map(|face| (face.family.clone(), family)));
        }
        for (font, entry) in library.fonts.iter().enumerate() {
            for (face, details) in entry.faces.iter().enumerate() {
                let answer = |instance| Answer::Face { font, face, instance };
                all.extend([&details.postscript, &details.full].map(|name| (name.clone(), answer(None))));
                all.extend(details.instances.iter().enumerate().map(|(index, instance)| (instance.postscript.clone(), answer(Some(index)))));
            }
            all.extend(entry.also.iter().map(|name| (name.clone(), Answer::Family(font))));
        }
        for (index, row) in self.stand_ins.iter().enumerate() {
            all.extend(row.names.iter().map(|name| (name.clone(), Answer::StandIn(index))));
        }
        all
    }

    fn find(&'static self, name: &str, stated: Stated) -> Option<Found> {
        let written = Written::new(name);
        let cuts = |mut left: Written, makers: bool| {
            std::iter::from_fn(move || {
                let current = (!left.letters.is_empty()).then(|| left.clone());
                left = left.without_last_word(makers).unwrap_or_default();
                current
            })
        };
        let answer = cuts(written.clone(), false)
            .find_map(|cut| self.whole.get(&cut.plain()))
            .or_else(|| cuts(written.clone(), true).find_map(|cut| self.bare.get(&cut.without_makers().plain())))?;
        Some(self.found(*answer, &written, stated))
    }

    fn found(&'static self, answer: Answer, written: &Written, stated: Stated) -> Found {
        let fonts = &library().fonts;
        let named = written.style();
        let (font, row, own) = match answer {
            Answer::Family(font) => (&fonts[font], None, named),
            Answer::StandIn(row) => {
                let row = &self.stand_ins[row];
                let family = library().font(&row.family).expect("every import row names a bundled font");
                let chosen_narrow_or_wide = Written::new(&row.original).style().width.is_some();
                let named = Stated { width: named.width.filter(|_| !chosen_narrow_or_wide), ..named };
                (family, Some(row), named)
            }
            Answer::Face { font, face, instance } => {
                let face = &fonts[font].faces[face];
                let axes = instance.map(|index| face.instances[index].axes.clone()).unwrap_or_default();
                let named = Stated {
                    weight: Some(axes.get("wght").copied().unwrap_or(f32::from(face.weight))),
                    width: Some(axes.get("wdth").copied().unwrap_or(face.width)),
                    italic: Some(face.italic),
                };
                let style = Style::of(None, stated, named, axes);
                return Found { font: &fonts[font], style, stand_in: None };
            }
        };
        let axes = row.map(|row| row.axes.clone()).unwrap_or_default();
        Found { font, style: Style::of(row, stated, own, axes), stand_in: row }
    }
}

impl Style {
    fn of(row: Option<&StandIn>, stated: Stated, named: Stated, mut axes: BTreeMap<String, f32>) -> Self {
        axes.retain(|tag, _| tag != "wght" && tag != "wdth");
        let original = stated.weight.or(named.weight);
        Self {
            weight: row.and_then(|row| row.weight.or(Some(row.as_heavy_as(original?)))).or(original).unwrap_or(400.0),
            width: row.and_then(|row| row.width).or(stated.width).or(named.width).unwrap_or(100.0),
            italic: stated.italic.or(named.italic).unwrap_or(false),
            axes,
        }
    }
}

pub fn stated_by(style: &str) -> Stated {
    Written::new(style).style()
}

#[derive(Clone, Debug, Default)]
struct Written {
    letters: Vec<char>,
    starts: Vec<bool>,
}

impl Written {
    fn new(name: &str) -> Self {
        let plain = |letter: char| match letter {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(letter as u32 - 0xFEE0).unwrap_or(letter),
            '\u{3000}' => ' ',
            _ => letter,
        };
        let (family, last) = name.split_once('-').unwrap_or((name, ""));
        let weight = LETTERS_FOR_WEIGHTS.iter().find(|(letter, _)| *letter == last).map(|(_, word)| format!("{family}-{word}"));
        let all: Vec<char> = weight.as_deref().unwrap_or(name).chars().map(plain).collect();
        let (mut written, mut gap) = (Self::default(), true);
        for (index, &letter) in all.iter().enumerate() {
            if letter.is_whitespace() || matches!(letter, '-' | '_' | ',') {
                gap = true;
                continue;
            }
            let before = index.checked_sub(1).map(|index| all[index]);
            let after = all.get(index + 1);
            let capital = letter.is_uppercase()
                && before.is_none_or(|before| !before.is_uppercase() || after.is_some_and(|after| after.is_lowercase()));
            let new_script = before.is_some_and(|before| letter.is_ascii_alphabetic() && !before.is_ascii());
            written.letters.push(letter);
            written.starts.push(gap || capital || new_script);
            gap = false;
        }
        written
    }

    fn plain(&self) -> String {
        self.letters.iter().flat_map(|letter| letter.to_lowercase()).collect()
    }

    fn ends_with(&self, word: &str) -> bool {
        let start = self.letters.len().wrapping_sub(word.len());
        self.letters.len() > word.len()
            && self.starts[start]
            && self.letters[start..].iter().zip(word.chars()).all(|(letter, other)| letter.eq_ignore_ascii_case(&other))
    }

    fn cut(&self, last: usize) -> Self {
        let kept = self.letters.len() - last;
        Self { letters: self.letters[..kept].to_vec(), starts: self.starts[..kept].to_vec() }
    }

    fn last_maker(&self) -> Option<&'static str> {
        MAKERS_LAST.into_iter().find(|maker| {
            self.letters.len() > maker.len() && self.letters[self.letters.len() - maker.len()..].iter().copied().eq(maker.chars())
        })
    }

    fn without_makers(&self) -> Self {
        let mut left = self.clone();
        for maker in MAKERS_FIRST {
            if left.letters.len() > maker.len() && left.letters.iter().copied().take(maker.len()).eq(maker.chars()) {
                left = Self { letters: left.letters[maker.len()..].to_vec(), starts: left.starts[maker.len()..].to_vec() };
            }
        }
        while let Some(maker) = left.last_maker() {
            left = left.cut(maker.len());
        }
        left
    }

    fn last_word(&self) -> Option<(usize, Stated)> {
        let weights = WEIGHTS.iter().map(|&(word, weight)| (word, Stated { weight: Some(weight), ..Stated::default() }));
        let widths = WIDTHS.iter().map(|&(word, width)| (word, Stated { width: Some(width), ..Stated::default() }));
        let slants = SLANTS.iter().map(|&word| (word, Stated { italic: Some(true), ..Stated::default() }));
        weights
            .chain(widths)
            .chain(slants)
            .filter(|(word, _)| self.ends_with(word))
            .max_by_key(|(word, _)| word.len())
            .map(|(word, stated)| (word.len(), stated))
    }

    fn without_last_word(&self, makers: bool) -> Option<Self> {
        let maker = self.last_maker().filter(|_| makers).map(str::len);
        self.last_word().map(|(length, _)| length).or(maker).map(|length| self.cut(length))
    }

    fn style(&self) -> Stated {
        let (mut left, mut style) = (self.clone(), Stated::default());
        loop {
            if let Some((length, stated)) = left.last_word() {
                style.weight = style.weight.or(stated.weight);
                style.width = style.width.or(stated.width);
                style.italic = style.italic.or(stated.italic);
                left = left.cut(length);
            } else if let Some(maker) = left.last_maker() {
                left = left.cut(maker.len());
            } else {
                return style;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_has_a_guess_for_any_name() {
        for (language, row) in GUESSES.iter() {
            assert_eq!(library().guess("Nobody Knows", Stated::default(), language).stand_in.unwrap().names, [""], "{language}");
            assert!(library().font(&row.family).is_some(), "{row:?}");
        }
    }

    #[test]
    fn no_name_has_two_answers_at_any_step() {
        let family = |answer: Answer| match answer {
            Answer::Family(font) | Answer::Face { font, .. } => &library().fonts[font].id,
            Answer::StandIn(row) => &NAMES.stand_ins[row].family,
        };
        let settings = |row: usize| StandIn { original: String::new(), names: Vec::new(), fit: 0, ..NAMES.stand_ins[row].clone() };
        let steps: [fn(&str) -> String; 2] = [|name| Written::new(name).plain(), |name| Written::new(name).without_makers().plain()];
        for step in steps {
            let mut seen = HashMap::new();
            for (name, answer) in NAMES.all(library()) {
                let (first_name, first) = seen.entry(step(&name)).or_insert((name.clone(), answer));
                let differ = matches!((*first, answer), (Answer::StandIn(one), Answer::StandIn(other)) if settings(one) != settings(other));
                assert!(!differ && family(*first) == family(answer), "{first_name} is {first:?} and {name} is {answer:?}");
            }
        }
    }
}
