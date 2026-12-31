use super::*;
use crate::{Localizer, font_files::{FontData, FontFile, FontPlace, LibraryFonts, unpack_font}, font_pictures::{FontPictureReply, draw_font_picture}, font_replacements::{device_font_note, replaced_fonts}, fonts::{AddedFont, Emphasis, FontGroup, FontMemory, FontPick, FontShelf, FontWords, GroupStart, KnownFonts, tests::MENU_FONT_FILE}};
use layer_core::authored::text::{CharStyle, Frame, ParagraphStyle, Story, WritingMode};
use layer_text::{ComposeInput, Composer, Outcome, Work};

pub(crate) fn renamed(id: &str, face: usize, names: &[(&str, &str)]) -> Arc<[u8]> {
    let file = &library().font(id).unwrap().faces[face].packed.as_ref().unwrap().file;
    let mut bytes = unpack_font(std::fs::read(format!("{}/../../assets/fonts/library/{file}", env!("CARGO_MANIFEST_DIR"))).unwrap()).unwrap();
    let wide = |name: &str| name.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in names.iter().flat_map(|(from, to)| [(from.as_bytes().to_vec(), to.as_bytes().to_vec()), (wide(from), wide(to))]) {
        assert_eq!(from.len(), to.len());
        let places: Vec<usize> = bytes.windows(from.len()).enumerate().filter(|(_, part)| *part == from).map(|(at, _)| at).collect();
        for at in places { bytes[at..at + to.len()].copy_from_slice(&to); }
    }
    bytes.into()
}

struct Device { files: HashMap<String, Arc<[u8]>>, fonts: LibraryFonts }

impl Device {
    fn new() -> Self {
        let komik = [("Comic", "Komik")];
        let faces = library().font("comic-neue").unwrap().faces.len();
        let mut files: HashMap<String, Arc<[u8]>> = (0..faces).map(|face| (format!("komik-{face}.ttf"), renamed("comic-neue", face, &komik))).collect();
        files.insert("ours.ttf".into(), renamed("comic-neue", 0, &[]));
        files.insert("broken.ttf".into(), Arc::from(&b"not a font"[..]));
        files.insert("asa.ttf".into(), renamed("dotgothic16", 0, &[("DotGothic", "AsaGothic"), ("ドット", "アサヒ")]));
        files.insert("qrimo.ttf".into(), renamed("arimo", 0, &[("Arimo", "Qrimo")]));
        let mut names: Vec<_> = files.keys().cloned().collect();
        names.sort();
        let fonts = LibraryFonts::new(MENU_FONT_FILE);
        fonts.know_device(names.iter().filter_map(|name| DeviceFace::read(name, files[name].clone(), 0)).collect());
        Self { files, fonts }
    }
    fn deliver(&self, file: FontFile) -> String {
        let (name, font) = match &file.place {
            FontPlace::Device { file: name, .. } => (name.to_string(), self.files.get(&**name).and_then(|bytes| FontData::of_device(bytes.to_vec(), [7; 32], &file.place))),
            FontPlace::Packaged(name) => {
                let path = format!("{}/../../assets/{}", env!("CARGO_MANIFEST_DIR"), name.replace("fonts/", "fonts/library/"));
                (name.clone(), Some(unpack_font(std::fs::read(path).unwrap()).unwrap().into()))
            }
            FontPlace::Own(_) => panic!("nothing was added"),
        };
        self.fonts.arrived(file, font);
        name
    }
    fn shelf(&self, text: &str) -> FontShelf {
        let mut shelf = FontShelf::default();
        shelf.know(&self.fonts.known());
        shelf.open(FontWords { text: text.into(), typed: true, ..FontWords::default() });
        shelf
    }
}

fn names(shelf: &FontShelf, language: UiLanguage) -> Vec<Arc<str>> {
    shelf.rows(FontGroup::Device, &FontMemory::default(), language).into_iter().map(|row| row.name).collect()
}
fn dressed(shelf: &FontShelf, id: &str) -> (CharStyle, Vec<FontDescriptor>) {
    let (mut chars, mut fonts) = (CharStyle::new(0), Vec::new());
    shelf.dress(&FontPick::plain(id), &mut chars, &mut fonts);
    (chars, fonts)
}
fn story(text: &str, font: FontDescriptor) -> Arc<Story> {
    Arc::new(Story::plain(text, font, CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap())
}

#[test]
fn a_family_is_one_row_under_its_own_name_and_ours_stay_in_the_library() {
    let device = Device::new();
    let shelf = device.shelf("Boom");
    let english = Localizer::shared(UiLanguage::English);
    assert_eq!(names(&shelf, UiLanguage::English), ["AsaGothic16", "Komik Neue", "Qrimo"].map(Arc::from));
    assert_eq!(names(&shelf, UiLanguage::Japanese), ["Komik Neue", "Qrimo", "アサヒゴシック16"].map(Arc::from));
    assert_eq!(shelf.groups(&FontMemory::default(), UiLanguage::Japanese).last(), Some(&(FontGroup::Device, GroupStart::Line)));
    assert_eq!(shelf.count(FontGroup::Device, &FontMemory::default()), 3);
    for asked in ["アサヒ", "asa gothic", "AsaGothic16-Regular"] {
        assert_eq!(&*shelf.search(asked, &FontMemory::default(), &english)[0].name, "AsaGothic16", "{asked}");
    }
    assert!(shelf.search("comic neue", &FontMemory::default(), &english).iter().all(|row| !row.pick.font.starts_with("device-")));
    assert_eq!(shelf.place(Some("device-komikneue"), &FontMemory::default(), UiLanguage::English), FontGroup::Device);
    assert!(!FontShelf::default().groups(&FontMemory::default(), UiLanguage::English).iter().any(|(group, _)| *group == FontGroup::Device));
}

#[test]
fn bold_and_italic_choose_the_face_the_axis_or_a_drawn_effect() {
    let device = Device::new();
    let shelf = device.shelf("Boom");
    let both = |_| Emphasis { bold: true, italic: true };
    let (mut chars, mut fonts) = dressed(&shelf, "device-komikneue");
    assert_eq!((fonts[0].weight, fonts[0].slant), (Some(400.), Some(FontSlant::Upright)), "a family starts with its plain style");
    shelf.emphasize(&both, &mut chars, &mut fonts);
    let bold = &fonts[chars.face as usize];
    assert!(bold.weight == Some(700.) && slanted(bold) && chars.synthesis.is_none(), "{bold:?}");
    assert_eq!((shelf.worn(bold).as_deref(), shelf.emphasis(&chars, &fonts)), (Some("device-komikneue"), both(Emphasis::default())));
    shelf.dress(&FontPick::plain("device-qrimo"), &mut chars, &mut fonts);
    assert_eq!((chars.axes.as_deref(), chars.synthesis), (Some(&[(Tag4(*b"wght"), 700.)][..]), Some(marks(false, true))), "the look stays with another font");
    shelf.dress(&FontPick::plain("device-asagothic16"), &mut chars, &mut fonts);
    assert_eq!((chars.axes.as_deref(), chars.synthesis), (None, Some(marks(true, true))));
}

#[test]
fn a_font_is_read_when_it_is_drawn_and_its_name_stands_in_for_letters_it_lacks() {
    let device = Device::new();
    let mut shelf = device.shelf("한글");
    let pick = FontPick::plain("device-komikneue").seen_in(None);
    let draw = |shelf: &FontShelf| draw_font_picture(&shelf.sample(&pick).unwrap(), 200., &device.fonts);
    assert_eq!(&*shelf.sample(&pick).unwrap().text, "한글");
    assert_eq!(draw(&shelf), FontPictureReply::WaitsForFonts);
    let first = device.deliver(device.fonts.next_file().unwrap());
    assert!(first.starts_with("komik-"), "{first}");
    assert!(shelf.know(&device.fonts.known()) && !shelf.know(&device.fonts.known()));
    assert_eq!((&*shelf.sample(&pick).unwrap().text, shelf.sampled(&pick)), ("Komik Neue", true));
    device.fonts.forget_rows();
    assert!(matches!(draw(&shelf), FontPictureReply::Ready(_)) && device.fonts.next_file().is_none());
}

#[test]
fn a_font_without_our_letters_shows_some_of_its_own() {
    let device = Device::new();
    let known = device.fonts.known();
    for (letters, sample) in [("0123\u{5B0}אבגד", "אבגד"), ("ءأابةتدرزلهوي", "ليلة هادئة"), ("✁✂✃ ", "✁✂✃")] {
        let letters = letters.chars().chain((sample == "ليلة هادئة").then_some('ئ')).collect();
        let family = DeviceFamily { letters: Some(letters), ..(*known.device[0]).clone() };
        let mut shelf = FontShelf::default();
        shelf.know(&KnownFonts { device: [Arc::new(family.clone())].into(), ..known.clone() });
        shelf.open(FontWords { text: "Boom".into(), typed: true, ..FontWords::default() });
        assert_eq!(&*shelf.sample(&FontPick::plain(family.id.clone()).seen_in(None)).unwrap().text, sample);
    }
}

#[test]
fn a_device_font_made_for_another_script_shows_its_own_letters() {
    let device = Device::new();
    let shown = |shelf: &FontShelf, id: &str| shelf.sample(&FontPick::plain(id).seen_in(None)).unwrap().text.to_string();
    assert_eq!(shown(&device.shelf("Boom"), "device-asagothic16"), "アサヒゴシック16");
    assert_eq!(shown(&device.shelf("山 Boom"), "device-asagothic16"), "山 Boom");
    assert_eq!(shown(&device.shelf("Boom"), "device-qrimo"), "Boom");
    let known = device.fonts.known();
    let every_script = "Ж 夜空のムコウ ليلة هادئة ราตรีสวัสดิ์ לילה טוב";
    for (letters, sample) in [
        ("Ж 夜空のムコウ", "夜空のムコウ"), ("밤하늘 별빛 夜空", "밤하늘 별빛"), ("春风十里 夜空のムコウ", "春风十里"), ("ليلة هادئة", "ليلة هادئة"), ("ราตรีสวัสดิ์", "ราตรีสวัสดิ์"), ("לילה טוב", "לילה טוב"),
        ("Ж ليلة هادئة", "Boom"), (every_script, "Boom"),
    ] {
        let letters: Letters = "Bom".chars().chain(letters.chars()).collect();
        let family = DeviceFamily { letters: Some(letters.clone()), ..(*known.device[1]).clone() };
        let added = AddedFont { id: "added".into(), name: "Bom".into(), letters, descriptor: family.faces[0].descriptor.clone() };
        let mut shelf = FontShelf::default();
        shelf.know(&KnownFonts { device: [Arc::new(family.clone())].into(), added: [added].into(), ..known.clone() });
        shelf.open(FontWords { text: "Boom".into(), typed: true, ..FontWords::default() });
        for id in [&*family.id, "added"] { assert_eq!(shown(&shelf, id), sample, "{id}"); }
    }
}

#[test]
fn a_text_finds_the_devices_font_by_name_once_the_list_is_read() {
    let device = Device::new();
    let l = Localizer::shared(UiLanguage::English);
    let asked = FontDescriptor { postscript: Some("KomikNeue-Bold".into()), ..FontDescriptor::new(vec!["KomikNeue-Bold".into()]) };
    let text = story("Boom", asked);
    device.fonts.expect_fonts();
    assert_eq!(replaced_fonts(&text, &device.fonts), Some(text.clone()));
    let before = LibraryFonts::new(MENU_FONT_FILE);
    before.expect_fonts();
    assert_eq!(replaced_fonts(&text, &before), None, "the list isn't read yet");
    before.all_known();
    let replaced = replaced_fonts(&text, &before).unwrap();
    assert!(replaced.chars[0].stand_in.is_some());
    let mut composer = Composer::new();
    let result = loop {
        match composer.compose(&ComposeInput::new(text.clone(), Arc::new(Frame::point())), &device.fonts, &mut Work::default()) {
            Outcome::Ready(done) => break done.result,
            Outcome::NeedAssets(_) => { device.deliver(device.fonts.next_file().expect("the font is asked for")); }
            other => panic!("{other:?}"),
        }
    };
    let face = &result.faces[0].descriptor;
    assert_eq!((result.faces.len(), face.postscript.as_deref(), face.digest), (1, Some("KomikNeue-Bold"), Some([7; 32])));
    let note = |style: &CharStyle, table: &[FontDescriptor], fonts| device_font_note(style, table, fonts, &l);
    assert_eq!(note(&text.chars[0], &text.fonts, &device.fonts), Some(l.text(crate::MessageId::FONTS_DEVICE_NOTE)));
    assert_eq!(note(&replaced.chars[0], &replaced.fonts, &device.fonts), None);
}

#[test]
fn a_browsers_font_is_found_in_its_file_by_name() {
    let device = Device::new();
    let bytes = &device.files["qrimo.ttf"];
    let inside = DeviceFace::read("", bytes.clone(), 0).unwrap().candidate.descriptor;
    let postscript = inside.postscript.as_deref().unwrap();
    let listed = [("Qrimo", "Bold Italic", "Qrimo-BoldItalic"), ("Qrimo", "Regular", postscript), ("Arimo", "Regular", "Arimo"), ("", "Regular", "Nameless")];
    device.fonts.offer_device();
    let mut shelf = device.shelf("Boom");
    assert!(shelf.asks_for_device());
    device.fonts.know_device(listed.iter().filter_map(|(family, style, name)| DeviceFace::named(name, family, style, name)).collect());
    assert!(shelf.know(&device.fonts.known()) && !shelf.asks_for_device());
    assert_eq!(names(&shelf, UiLanguage::English), ["Qrimo".into()]);
    let (mut chars, mut fonts) = dressed(&shelf, "device-qrimo");
    assert_eq!((fonts[0].postscript.as_deref(), fonts[0].face), (Some(postscript), None));
    shelf.emphasize(&|_| Emphasis { bold: true, italic: true }, &mut chars, &mut fonts);
    assert_eq!(fonts[chars.face as usize].postscript.as_deref(), Some("Qrimo-BoldItalic"));
    let place = FontPlace::Device { file: postscript.into(), face: None, postscript: Some(postscript.into()) };
    assert!(FontData::of_device(bytes.to_vec(), [7; 32], &place).is_some());
    assert!(FontData::of_device(b"not a font".to_vec(), [7; 32], &place).is_none());
}

#[test]
fn large_fonts_of_one_text_stay_while_unused_ones_make_room() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    let faces = ["one", "two", "three", "four"].map(|name| DeviceFace::named(name, name, "Regular", name).unwrap());
    fonts.know_device(faces.to_vec());
    let keys: Vec<FaceKey> = (0..4).map(|at| FaceKey(DEVICE + at)).collect();
    let load = |key: &FaceKey| layer_text::FontSource::load(&fonts, *key);
    let ready = |key: &FaceKey| matches!(load(key), layer_text::Load::Ready(_));
    let fetch = |key: &FaceKey| { load(key); let file = fonts.next_file().unwrap(); fonts.arrived(file, Some(vec![0; 40 << 20].into())); };
    fetch(&keys[0]);
    assert!(ready(&keys[0]));
    fetch(&keys[1]);
    assert!(ready(&keys[0]) && ready(&keys[1]), "both are needed at once");
    fetch(&keys[2]);
    assert!(ready(&keys[1]) && ready(&keys[2]));
    fetch(&keys[3]);
    assert!(ready(&keys[1]) && ready(&keys[2]) && !ready(&keys[0]), "what the last text used stays");
}

#[test]
fn a_font_that_two_readers_fetch_stays_known_when_one_of_them_fails() {
    for first_fails in [false, true] {
        let fonts = LibraryFonts::new(MENU_FONT_FILE);
        let faces = ["one", "two", "three"].map(|name| DeviceFace::named(name, name, "Regular", name).unwrap());
        fonts.know_device(faces.to_vec());
        let load = |at: u64| layer_text::FontSource::load(&fonts, FaceKey(DEVICE + at));
        let next = |at: u64| { load(at); fonts.next_file().unwrap() };
        let read = |succeeds: bool| succeeds.then(|| vec![0; 40 << 20].into());
        let file = next(0);
        assert_eq!(fonts.take_wanted_files().first(), Some(&file));
        fonts.install_file(file.clone(), read(!first_fails));
        fonts.arrived(file, read(first_fails));
        assert!(matches!(load(0), layer_text::Load::Ready(_)));
        for other in [1, 2] { fonts.arrived(next(other), read(true)); }
        assert!(matches!(load(0), layer_text::Load::Pending(_)), "it can be read again after it made room");
    }
}
