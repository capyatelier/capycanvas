use crate::{UiLanguage, fonts::{HEAVY, LOOKS_BOLD, REGULAR, marks, slanted, squeezed}};
use font_library::{Letters, family_names, library, stated_by};
use layer_core::authored::text::{FamilyClass, FontDescriptor, FontSlant, Tag4};
use layer_text::{Candidate, FaceKey, FontOrigin, describe_font};
use std::{collections::{HashMap, HashSet}, sync::{Arc, LazyLock}};

static OURS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    let names = library().fonts.iter().flat_map(|font| [&font.name].into_iter().chain(font.local.values()).chain(&font.also).chain(font.faces.iter().map(|face| &face.family)));
    names.map(|name| squeezed(name)).collect()
});

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceFace { file: Arc<str>, names: Vec<(String, Arc<str>)>, candidate: Candidate }

impl DeviceFace {
    pub fn read(file: &str, bytes: impl AsRef<[u8]> + Send + Sync + 'static, index: u32) -> Option<Self> {
        let names: Vec<_> = family_names(bytes.as_ref(), index).into_iter().map(|(language, name)| (language, Arc::from(name))).collect();
        let candidate = describe_font(bytes, index, None, None, FontOrigin::Device).filter(|_| !names.is_empty())?;
        Some(Self { file: file.into(), names, candidate })
    }
    pub fn named(file: &str, family: &str, style: &str, postscript: &str) -> Option<Self> {
        let stated = stated_by(style);
        let descriptor = FontDescriptor {
            subfamily: Some(style.into()), postscript: Some(postscript.into()), weight: Some(stated.weight.map_or(REGULAR, f64::from)),
            width: Some(f64::from(stated.width.unwrap_or(100.)) / 100.), slant: Some(if stated.italic == Some(true) { FontSlant::Italic } else { FontSlant::Upright }),
            ..FontDescriptor::new(vec![family.into()])
        };
        let candidate = Candidate {
            key: FaceKey(0), descriptor, axes: Vec::new(), scripts: Vec::new(), languages: Vec::new(), origin: FontOrigin::Device, catalog_order: 0,
            family_class: FamilyClass::Unknown, is_color: false, is_icon_font: false, is_menu_font: false, fetchable: true,
        };
        (!family.is_empty()).then(|| Self { file: file.into(), names: vec![("en".into(), family.into())], candidate })
    }
    fn plainness(&self) -> (bool, u64, u64) {
        let font = &self.candidate.descriptor;
        let apart = |value: Option<f64>, usual: f64| ((value.unwrap_or(usual) - usual).abs() * 1000.) as u64;
        (slanted(font), apart(font.width, 1.), apart(font.weight, REGULAR))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DeviceFamily { pub id: Arc<str>, names: Vec<(String, Arc<str>)>, faces: Vec<Candidate>, pub(crate) letters: Option<Letters> }

impl DeviceFamily {
    pub fn name(&self, language: UiLanguage) -> &Arc<str> {
        let tag = language.tag().to_ascii_lowercase();
        let spoken = |wanted: &str| self.names.iter().find(|(known, _)| known.eq_ignore_ascii_case(wanted) || known.split('-').next().is_some_and(|known| known.eq_ignore_ascii_case(wanted)));
        let regions: &[&str] = match language { UiLanguage::SimplifiedChinese => &["zh-CN", "zh-Hans", "zh-SG"], UiLanguage::TraditionalChinese => &["zh-TW", "zh-Hant", "zh-HK"], _ => &[] };
        let found = regions.iter().copied().chain([tag.as_str(), tag.split('-').next().unwrap_or_default()]).find_map(spoken);
        found.or_else(|| spoken("en")).map_or(&self.names[0].1, |(_, name)| name)
    }
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.names.iter().map(|(_, name)| &**name).chain(self.faces.iter().filter_map(|face| face.descriptor.postscript.as_deref()))
    }
    pub(crate) fn has_weights(&self) -> bool {
        self.faces.iter().any(|face| face.axes.iter().any(|axis| axis.tag.0 == *b"wght") || face.descriptor.weight != self.faces[0].descriptor.weight)
    }
    pub(crate) fn has_italics(&self) -> bool { self.faces.iter().any(|face| slanted(&face.descriptor) != slanted(&self.faces[0].descriptor)) }
    pub(crate) fn drawn(&self, weight: f32, italic: bool) -> (FontDescriptor, Vec<(Tag4, f32)>, u8) {
        let reach = |face: &Candidate| {
            let axis = face.axes.iter().find(|axis| axis.tag.0 == *b"wght");
            axis.map_or(face.descriptor.weight.unwrap_or(REGULAR) as f32, |axis| weight.clamp(axis.min, axis.max))
        };
        let apart = |face: &&Candidate| (slanted(&face.descriptor) != italic, ((reach(face) - weight).abs() * 10.) as u32);
        let face = self.faces.iter().min_by_key(apart).expect("a family has a face");
        let axes = face.axes.iter().filter(|axis| axis.tag.0 == *b"wght" && reach(face) != axis.default).map(|axis| (axis.tag, reach(face))).collect();
        let thick = weight >= HEAVY && f64::from(reach(face)) < LOOKS_BOLD;
        (face.descriptor.clone(), axes, marks(thick, italic && !slanted(&face.descriptor)))
    }
}

const DEVICE: u64 = 1 << 33;

#[derive(Default)]
pub(crate) struct DeviceFonts { faces: Vec<(Candidate, Arc<str>, usize)>, by_name: HashMap<String, Vec<usize>>, families: Arc<[Arc<DeviceFamily>]> }

impl DeviceFonts {
    pub fn new(faces: Vec<DeviceFace>) -> Self {
        let mut families: Vec<Vec<DeviceFace>> = Vec::new();
        let mut places: HashMap<String, usize> = HashMap::new();
        for face in faces {
            let name = squeezed(&face.candidate.descriptor.families[0]);
            if name.starts_with('.') || OURS.contains(&name) || face.names.iter().any(|(_, name)| OURS.contains(&squeezed(name))) { continue; }
            let at = *places.entry(name).or_insert_with(|| { families.push(Vec::new()); families.len() - 1 });
            if families[at].iter().all(|known| known.candidate.descriptor != face.candidate.descriptor) { families[at].push(face); }
        }
        let mut fonts = Self::default();
        fonts.families = families.into_iter().enumerate().map(|(family, mut faces)| {
            faces.sort_by_key(DeviceFace::plainness);
            let names = faces[0].names.clone();
            let id = format!("device-{}", squeezed(&faces[0].candidate.descriptor.families[0])).into();
            let faces = faces.into_iter().map(|DeviceFace { file, names, candidate }| {
                let at = fonts.faces.len();
                let candidate = Candidate { key: FaceKey(DEVICE + at as u64), catalog_order: at as u32, fetchable: true, ..candidate };
                let called = names.iter().map(|(_, name)| &**name).chain(candidate.descriptor.postscript.as_deref()).map(squeezed);
                for name in called.collect::<HashSet<_>>() { fonts.by_name.entry(name).or_default().push(at); }
                fonts.faces.push((candidate.clone(), file, family));
                candidate
            }).collect();
            Arc::new(DeviceFamily { id, names, faces, letters: None })
        }).collect();
        fonts
    }
    pub fn families(&self) -> &Arc<[Arc<DeviceFamily>]> { &self.families }
    pub fn count(&self) -> usize { self.faces.len() }
    pub fn face(&self, key: FaceKey) -> Option<(&Candidate, &Arc<str>)> {
        self.faces.get(key.0.checked_sub(DEVICE)? as usize).map(|(candidate, file, _)| (candidate, file))
    }
    pub fn named<'a>(&'a self, asked: &'a FontDescriptor) -> impl Iterator<Item = &'a Candidate> {
        let names = asked.postscript.iter().chain(asked.families.iter()).map(|name| squeezed(name));
        let places: HashSet<usize> = names.filter_map(|name| self.by_name.get(&name)).flatten().copied().collect();
        places.into_iter().map(|at| &self.faces[at].0)
    }
    pub fn learn(&mut self, key: FaceKey, letters: Option<Letters>) {
        let Some(&(_, _, at)) = key.0.checked_sub(DEVICE).and_then(|at| self.faces.get(at as usize)) else { return };
        if self.families[at].letters.is_some() || self.families[at].faces[0].key != key { return; }
        let known = Arc::new(DeviceFamily { letters, ..(*self.families[at]).clone() });
        self.families = self.families.iter().enumerate().map(|(place, family)| if place == at { known.clone() } else { family.clone() }).collect();
    }
}

#[cfg(test)]
#[path = "device_fonts_tests.rs"]
pub(crate) mod tests;
