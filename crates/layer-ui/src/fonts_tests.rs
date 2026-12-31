use super::*;
use crate::{font_files::{EAST_ASIAN_FONT_FILE, FontPlace, LibraryFonts, font_digest, interface_font, unpack_font}, font_pictures::{FontPictureReply, draw_font_picture}, font_replacements::region_language};
use layer_text::{ComposeInput, Composer, Outcome, Work};

fn words(text: &str) -> FontWords { FontWords { text: text.into(), typed: true, ..FontWords::default() } }
fn shelf(text: &str) -> FontShelf {
    let mut shelf = FontShelf::default();
    shelf.open(words(text));
    shelf
}
fn ids(rows: &[FontRow]) -> Vec<&str> { rows.iter().map(|row| &*row.pick.font).collect() }
fn note(rows: &[FontRow], font: &str) -> Option<FontNote> { rows.iter().find(|row| &*row.pick.font == font).unwrap_or_else(|| panic!("{font} is listed")).note.clone() }
pub(crate) const MENU_FONT_FILE: &[u8] = include_bytes!("../../layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf");
fn library_fonts() -> Arc<LibraryFonts> { Arc::new(LibraryFonts::new(MENU_FONT_FILE)) }
pub(crate) fn fetch_all(fonts: &LibraryFonts) -> Vec<String> {
    std::iter::from_fn(|| {
        let file = fonts.next_file()?;
        let FontPlace::Packaged(name) = file.place.clone() else { panic!("{file:?} belongs to the painter") };
        let path = format!("{}/../../assets/{}", env!("CARGO_MANIFEST_DIR"), name.replace("fonts/", "fonts/library/"));
        fonts.arrived(file, std::fs::read(path).ok().and_then(|bytes| unpack_font(bytes).ok()).map(Into::into));
        Some(name)
    }).collect()
}
fn lay_out(composer: &mut Composer, story: &Arc<Story>, fonts: &LibraryFonts) -> (Arc<layer_core::authored::text::TextResult>, Vec<String>) {
    let mut fetched = Vec::new();
    loop {
        match composer.compose(&ComposeInput::new(story.clone(), Arc::new(layer_core::authored::text::Frame::point())), fonts, &mut Work::default()) {
            Outcome::Ready(proposal) => return (Arc::new(proposal.result), fetched),
            Outcome::NeedAssets(_) => {
                let files = fetch_all(fonts);
                assert!(!files.is_empty(), "a font that isn't there is asked for");
                fetched.extend(files);
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn every_listed_font_is_in_a_group_and_every_group_has_its_words_and_icon() {
    let unlisted: Vec<&str> = library().fonts.iter().map(|font| font.id.as_str()).filter(|id| !listed_fonts().any(|listed| listed == id)).collect();
    assert!(unlisted.iter().all(|id| id.contains("emoji") || id.contains("symbols") || id.contains("runic")), "{unlisted:?}");
    for group in FontGroup::STYLES.into_iter().chain(FontGroup::SCRIPTS) {
        assert!((10..=15).contains(&group.library_fonts().len()), "{group:?}");
        assert!(group.library_fonts().iter().all(|id| library().font(id).is_some()), "{group:?}");
        let mut row = group.library_fonts().iter().take(3).map(|id| shelf("Ab").name(id, UiLanguage::English)).collect::<Vec<_>>();
        row.dedup();
        assert_eq!(row.len(), 3, "{group:?}");
    }
    let icons: std::collections::BTreeSet<_> = FontGroup::ALL.into_iter().map(FontGroup::icon).collect();
    assert_eq!(icons.len(), FontGroup::ALL.len());
}

#[test]
fn the_interface_language_moves_its_own_group_and_changes_no_contents() {
    use FontGroup as G;
    use GroupStart as S;
    let (mut memory, shelf) = (FontMemory::default(), shelf("Ab"));
    let order = |memory: &FontMemory, language| shelf.groups(memory, language);
    let english = order(&memory, UiLanguage::English);
    assert_eq!(english.iter().map(|(group, _)| *group).collect::<Vec<_>>(), [&G::STYLES[..], &G::SCRIPTS[..]].concat());
    assert_eq!(english.iter().filter(|(_, start)| *start == S::Line).map(|(group, _)| *group).collect::<Vec<_>>(), [G::Japanese]);
    memory.used(FontPick::plain("bangers"), Some(G::Comic));
    assert_eq!(order(&memory, UiLanguage::German)[..2], [(G::Recent, S::Joined), (G::Comic, S::Line)]);
    for (language, own) in [(UiLanguage::Japanese, G::Japanese), (UiLanguage::Korean, G::Korean), (UiLanguage::SimplifiedChinese, G::Chinese), (UiLanguage::TraditionalChinese, G::Chinese), (UiLanguage::Thai, G::Thai)] {
        let groups = order(&memory, language);
        assert_eq!(groups[..3], [(G::Recent, S::Joined), (own, S::Joined), (G::Comic, S::Latin)]);
        assert_eq!(groups.len(), english.len() + 1);
        assert_eq!(groups.iter().filter(|(group, _)| *group == own).count(), 1);
        let names = |language| own.library_fonts().iter().map(|id| shelf.name(id, language)).collect::<Vec<_>>();
        assert!(own == G::Thai || names(language) != names(UiLanguage::English), "{own:?} has names in its own script");
    }
}

#[test]
fn fonts_that_have_all_the_letters_come_first_and_the_others_say_why() {
    let memory = FontMemory::default();
    let rows = shelf("도망쳐 BOOM! 👍").rows(FontGroup::Korean, &memory, UiLanguage::English);
    assert_eq!(ids(&rows).len(), FontGroup::Korean.library_fonts().len());
    assert_eq!(note(&rows, "nanum-gothic"), None);
    let lacking = rows.iter().position(|row| row.note.is_some()).unwrap_or(rows.len());
    assert!(rows[lacking..].iter().all(|row| row.note.is_some()));
    let kept: Vec<&str> = FontGroup::Korean.library_fonts().iter().map(String::as_str).filter(|id| rows[..lacking].iter().any(|row| *row.pick.font == **id)).collect();
    assert_eq!(ids(&rows[..lacking]), kept, "the order inside the group stays");
    let comic = shelf("도망쳐").rows(FontGroup::Comic, &memory, UiLanguage::English);
    assert!(comic.iter().all(|row| row.note == Some(FontNote::Sample)));
    let mixed = shelf("A도").rows(FontGroup::Comic, &memory, UiLanguage::English);
    assert!(mixed.iter().all(|row| row.note == Some(FontNote::Missing)));
    for text in ["Chạy", "Cha\u{323}y"] {
        assert_eq!(note(&shelf(text).rows(FontGroup::Comic, &memory, UiLanguage::English), "pangolin"), None, "{text:?}");
    }
    assert_eq!(note(&shelf("?! …").rows(FontGroup::Comic, &memory, UiLanguage::English), "comic-neue"), None);
    let mut phrase = FontShelf::default();
    phrase.open(FontWords::of("", 0..0, None, &Localizer::shared(UiLanguage::Japanese)));
    assert_eq!(&*phrase.words().text, "逃げろ！");
    assert!(phrase.rows(FontGroup::Comic, &memory, UiLanguage::Japanese).iter().all(|row| row.note.is_none()), "no notes before anything is typed");
}

#[test]
fn a_font_made_for_another_script_shows_its_own_letters_until_those_are_typed() {
    let memory = FontMemory::default();
    let phrase = |language| {
        let mut shelf = FontShelf::default();
        shelf.open(FontWords::of("", 0..0, None, &Localizer::shared(language)));
        shelf
    };
    let shown = |shelf: &FontShelf, id: &str, group| {
        let preview = FontPick::plain(id).seen_in(Some(group));
        shelf.sample(&preview).map_or_else(|| { assert_eq!(preview.script, None, "{id}"); ready_made_words(id) }, |story| story.text.clone())
    };
    for (shelf, note) in [(phrase(UiLanguage::English), None), (shelf("Run!"), Some(FontNote::Sample))] {
        for group in FontGroup::SCRIPTS {
            for id in group.library_fonts() { assert_eq!(script_of(&shown(&shelf, id, group)), Some(group), "{id} in {group:?}"); }
            assert!(shelf.rows(group, &memory, UiLanguage::English).iter().all(|row| row.note == note), "{group:?}");
        }
        for (id, group) in [("oi", FontGroup::Retro), ("noto-sans-cjk", FontGroup::Plain)] { assert_eq!(shown(&shelf, id, group), shelf.words.text, "{id}"); }
    }
    assert_eq!(&*shown(&shelf("Run! 도망쳐"), "nanum-gothic", FontGroup::Korean), "Run! 도망쳐");
    assert_eq!(&*shown(&shelf("山"), "dotgothic16", FontGroup::Japanese), "山");
    let japanese = phrase(UiLanguage::Japanese);
    assert_eq!(&*shown(&japanese, "dotgothic16", FontGroup::Japanese), "逃げろ！");
    for id in FontGroup::Korean.library_fonts() { assert_eq!(script_of(&shown(&japanese, id, FontGroup::Korean)), Some(FontGroup::Korean), "{id}"); }
}

#[test]
fn it_opens_at_the_font_in_use_or_at_the_script_that_font_cannot_write() {
    use FontGroup as G;
    let mut memory = FontMemory::default();
    let place = |text: &str, tag: Option<&str>, current: &str, memory: &FontMemory, language| {
        let mut shelf = shelf(text);
        shelf.words.language = tag.map(Into::into);
        shelf.place(Some(current), memory, language)
    };
    assert_eq!(place("Run!", None, "comic-neue", &memory, UiLanguage::English), G::Comic);
    assert_eq!(place("도망쳐!", None, "comic-neue", &memory, UiLanguage::English), G::Korean);
    assert_eq!(place("Run! 逃げろ", None, "comic-neue", &memory, UiLanguage::English), G::Japanese);
    assert_eq!(place("快跑", None, "comic-neue", &memory, UiLanguage::English), G::Chinese);
    assert_eq!(place("快跑", Some("ja"), "comic-neue", &memory, UiLanguage::Korean), G::Japanese);
    assert_eq!(place("山", None, "comic-neue", &memory, UiLanguage::Korean), G::Korean);
    assert_eq!(place("山", None, "comic-neue", &memory, UiLanguage::Thai), G::Chinese);
    assert_eq!(place("หนี", None, "comic-neue", &memory, UiLanguage::Russian), G::Thai);
    assert_eq!(place("اهربوا", None, "comic-neue", &memory, UiLanguage::English), G::Arabic);
    assert_eq!(place("Run!", None, "noto-sans-cjk", &memory, UiLanguage::English), G::Plain);
    assert_eq!(place("Run!", None, "noto-sans-cjk", &memory, UiLanguage::Korean), G::Korean);
    memory.used(FontPick::plain("noto-sans-cjk"), Some(G::Chinese));
    assert_eq!(place("Run!", None, "noto-sans-cjk", &memory, UiLanguage::English), G::Chinese);
}

#[test]
fn search_finds_names_in_any_script_stand_ins_and_groups_in_that_order() {
    let (memory, shelf) = (FontMemory::default(), shelf("Ab"));
    let find = |query: &str, language| shelf.search(query, &memory, &Localizer::shared(language));
    let english = |query: &str| find(query, UiLanguage::English);
    assert_eq!(ids(&english("oswald"))[0], "oswald");
    assert_eq!(ids(&english("나눔고딕"))[0], "nanum-gothic");
    for name in ["Helvetica", "ArialMT", "HelveticaNeue-Bold"] {
        let rows = english(name);
        assert_eq!(&*rows[0].pick.font, "arimo", "{name}");
        assert!(matches!(&rows[0].note, Some(FontNote::Like(_))), "{name}");
    }
    assert_eq!(note(&english("helv"), "arimo"), Some(FontNote::Like("Helvetica".into())));
    assert_eq!(ids(&english("comic neue"))[0], "comic-neue");
    assert!(ids(&english("typewriter")).starts_with(&["limelight"]) || ids(&english("typewriter")).contains(&"special-elite"));
    assert!(ids(&english("serif")).contains(&"tinos"));
    assert!(ids(&find("手書き", UiLanguage::Japanese)).contains(&"caveat"));
    for language in [UiLanguage::Japanese, UiLanguage::English] {
        let mincho_rows = find("みんちょう", language);
        let mincho = ids(&mincho_rows);
        assert!(mincho.contains(&"tinos") && mincho.contains(&"eb-garamond"), "{language:?}: {mincho:?}");
        let gothic_rows = find("ごしっく", language);
        let gothic = ids(&gothic_rows);
        assert!(gothic.contains(&"arimo") && gothic.contains(&"noto-sans-cjk") && gothic.contains(&"dotgothic16"), "{language:?}: {gothic:?}");
    }
    assert!(english("バタン").is_empty() || !english("바탕").is_empty());
    assert!(english("zzqx").is_empty() && english("  ").is_empty());
    for query in ["s", "comic", "noto", "gothic", "mono"] {
        let mut found = english(query).into_iter().map(|row| row.pick.font).collect::<Vec<_>>();
        let count = found.len();
        found.sort();
        found.dedup();
        assert_eq!(found.len(), count, "{query}: a font is found once");
        assert!(found.iter().all(|id| listed_fonts().any(|listed| **listed == **id)), "{query}");
    }
}

#[test]
fn recent_keeps_the_favorites_and_the_last_eight_and_reads_what_it_can() {
    let mut memory = FontMemory::default();
    memory.set_favorite(FontPick::plain("caveat"), true);
    for id in FontGroup::Comic.library_fonts() { memory.used(FontPick::plain(id.as_str()), Some(FontGroup::Comic)); }
    memory.used(FontPick::plain("caveat"), None);
    let rows = shelf("Ab").rows(FontGroup::Recent, &memory, UiLanguage::English);
    assert_eq!(rows.len(), 1 + RECENT_FONTS);
    assert!(rows[0].favorite && &*rows[0].pick.font == "caveat");
    assert_eq!(ids(&rows)[1], FontGroup::Comic.library_fonts().last().unwrap());
    memory.set_favorite(FontPick::plain("caveat"), false);
    assert_eq!(ids(&shelf("Ab").rows(FontGroup::Recent, &memory, UiLanguage::English)).iter().filter(|id| **id == "caveat").count(), 1);
    let read: FontMemory = serde_json::from_value(serde_json::json!({
        "favorites": [{ "font": "caveat" }, 7, { "font": "from-a-later-version" }], "recent": "no", "groups": { "caveat": "handwriting", "oi": "a-new-group" }, "later": 1,
    })).unwrap();
    assert_eq!((read.favorites.len(), read.recent.len(), read.groups.len()), (2, 0, 1));
    assert_eq!(shelf("Ab").count(FontGroup::Recent, &read), 1, "a font this version doesn't know stays saved and unlisted");
    assert_eq!(serde_json::from_value::<FontMemory>(serde_json::to_value(&memory).unwrap()).unwrap(), memory);
}

#[test]
fn the_rows_show_the_selected_words_or_the_line_around_the_caret() {
    let l = Localizer::shared(UiLanguage::English);
    let shown = |text: &str, selected| FontWords::of(text, selected, None, &l).text.to_string();
    assert_eq!(shown("First line\nSecond line", 12..12), "Second line");
    assert_eq!(shown("First line\nSecond line", 6..17), "line Second");
    assert_eq!(shown("\n", 0..0), l.text(MessageId::FONTS_PHRASE).to_string());
    let long = "word ".repeat(40) + "here" + &" after".repeat(20);
    let near = shown(&long, 202..202);
    assert!(near.starts_with("word") && near.find("here").is_some_and(|at| at < LONGEST_SAMPLE), "{near}");
    let style = CharStyle { case: Some(TextCase::Uppercase), ..CharStyle::new(0) };
    assert_eq!(FontWords::of("straße", 0..0, Some(&style), &l).drawn(), "STRASSE");
}

#[test]
fn a_chosen_font_carries_a_weight_the_painter_chose_and_a_like_row_its_own_settings() {
    let shelf = shelf("Ab");
    let (mut chars, mut fonts) = (CharStyle::new(0), Vec::new());
    let weight = |chars: &CharStyle, fonts: &[FontDescriptor]| wished(chars, *b"wght").or(fonts[chars.face as usize].weight).unwrap();
    shelf.dress(&FontPick::plain("comic-neue"), &mut chars, &mut fonts);
    let bold = library().font("comic-neue").unwrap().faces.iter().find(|face| face.weight == 700 && !face.italic).expect("a bold face");
    fonts.push(described("comic-neue", "Comic Neue", bold));
    chars.face = 1;
    shelf.dress(&FontPick::plain("open-sans"), &mut chars, &mut fonts);
    assert_eq!((weight(&chars, &fonts), fonts[chars.face as usize].catalog.as_deref()), (700., Some("open-sans")));
    let is_bold = |chars: &CharStyle, fonts: &[FontDescriptor]| shelf.emphasis(chars, fonts).bold;
    for id in ["bangers", "anton", "open-sans"] {
        shelf.dress(&FontPick::plain(id), &mut chars, &mut fonts);
        assert!(is_bold(&chars, &fonts), "Bold stays on in {id}");
    }
    assert_eq!(weight(&chars, &fonts), 700.);
    shelf.emphasize(&|now| Emphasis { bold: false, ..now }, &mut chars, &mut fonts);
    assert_eq!((weight(&chars, &fonts), is_bold(&chars, &fonts)), (400., false));
    shelf.dress(&FontPick { font: "fraunces".into(), like: Some("Cooper Black".into()) }, &mut chars, &mut fonts);
    assert_eq!((weight(&chars, &fonts), wished(&chars, *b"SOFT")), (900., Some(100.)));
    let before = (chars.clone(), fonts.clone());
    shelf.dress(&FontPick::plain("fraunces"), &mut chars, &mut fonts);
    assert_eq!((chars.clone(), fonts.clone()), before, "the font in use stays as it is");
    fonts.push(FontDescriptor::new(vec!["Cooper Black".into()]));
    chars.stand_in = Some(Box::new(StandIn { face: std::mem::replace(&mut chars.face, fonts.len() as u64 - 1), size_ratio: 0.9, width_ratio: 1., axes: Box::default(), features: Box::default(), synthesis: 0, language: None, case: None }));
    shelf.dress(&FontPick { font: "fraunces".into(), like: Some("Cooper Black".into()) }, &mut chars, &mut fonts);
    assert!(chars.stand_in.as_ref().is_some_and(|stand_in| stand_in.size_ratio == 0.9), "an accepted stand-in keeps its correction");
}

#[test]
fn a_like_row_brings_its_width_capitals_region_and_features_and_takes_only_those_along_when_it_goes() {
    let shelf = shelf("Ab");
    let off = (Tag4(*b"liga"), 0);
    let own = CharStyle { features: Some([off].into()), scale_x: Some(1.1), language: Some("pl".into()), case: Some(TextCase::Capitalize), ..CharStyle::new(0) };
    let (mut chars, mut fonts) = (own.clone(), Vec::new());
    let mut like = |name: &str| {
        let found = library().find(name, Stated::default()).unwrap();
        shelf.dress(&FontPick { font: found.font.id.as_str().into(), like: Some(name.into()) }, &mut chars, &mut fonts);
        let kept = CharStyle { face: 0, axes: None, synthesis: None, stand_in: None, ..chars.clone() };
        assert_eq!(kept, own, "{name} leaves the painter's own settings alone");
        chars.stand_in.as_deref().map(|with| {
            assert_eq!((with.face, with.size_ratio), (chars.face, 1.));
            (with.width_ratio, with.case, with.language.as_deref().map(str::to_owned), with.features.to_vec())
        })
    };
    assert_eq!(like("Arial Narrow"), Some((0.82f32.into(), None, None, vec![])));
    assert_eq!(like("Lemon Milk"), Some((1., Some(TextCase::Uppercase), None, vec![])));
    assert_eq!(like("Microsoft JhengHei"), Some((1., None, Some("zh-Hant-TW".into()), vec![])));
    assert_eq!(like("Didot"), Some((1., None, None, vec![(Tag4(*b"lnum"), 1)])));
    assert_eq!(like("Bodoni 72"), like("Didot"), "another name for the font in use");
    assert_eq!(like("Copperplate Gothic Light"), None);
    assert_eq!(like("Arial"), None);
    let regions: Vec<_> = library().stand_ins().iter().filter_map(|row| row.region.as_deref()).filter(|region| region_language(region).is_none()).collect();
    assert!(regions.is_empty(), "{regions:?}");
    let picture = shelf.sample(&FontPick { font: "arimo".into(), like: Some("Arial Narrow".into()) }.seen_in(None)).unwrap();
    let plain = shelf.sample(&FontPick::plain("arimo").seen_in(None)).unwrap();
    let fonts = library_fonts();
    let width = |story| { let laid_out = lay_out(&mut Composer::new(), story, &fonts).0; laid_out.clusters.iter().map(|cluster| cluster.advance[0]).sum::<f64>() };
    assert!((width(&picture) / width(&plain) - 0.82).abs() < 0.01);
}

#[test]
fn letters_wait_for_their_own_font_and_a_tapped_font_comes_before_the_rows_in_view() {
    let shelf = shelf("Boom");
    let fonts = library_fonts();
    for row in ["oswald", "tinos"] {
        assert_eq!(draw_font_picture(&shelf.sample(&FontPick::plain(row).seen_in(None)).unwrap(), 200., &fonts), FontPictureReply::WaitsForFonts);
    }
    let asked = shelf.sample(&FontPick::plain("bangers").seen_in(None)).unwrap();
    let mut composer = Composer::new();
    assert!(matches!(composer.compose(&ComposeInput::new(asked.clone(), Arc::new(layer_core::authored::text::Frame::point())), &*fonts, &mut Work::default()), Outcome::NeedAssets(_)));
    let first = fonts.next_file().unwrap();
    assert!(matches!(&first.place, FontPlace::Packaged(name) if name.to_lowercase().contains("bangers")) && fonts.next_file().is_none(), "one file at a time, the tapped one first");
    fonts.arrived(first, None);
    fonts.try_again();
    let (result, fetched) = lay_out(&mut composer, &asked, &fonts);
    assert_eq!(result.faces[0].descriptor.catalog.as_deref(), Some("bangers"));
    assert_eq!(result.faces[0].descriptor.digest, Some(library().font("bangers").unwrap().faces[0].sha256));
    assert_eq!(fetched.len(), 3, "the font and the two rows in view: {fetched:?}");
}

#[test]
fn letters_a_font_lacks_come_from_the_library_without_loading_every_font() {
    let story = shelf("Aعก☃").sample(&FontPick::plain("comic-neue").seen_in(None)).unwrap();
    let (result, fetched) = lay_out(&mut Composer::new(), &story, &library_fonts());
    let used: Vec<_> = result.faces.iter().filter_map(|face| face.descriptor.catalog.as_deref()).collect();
    assert!(used.contains(&"comic-neue") && used.contains(&"noto-kufi-arabic") && used.contains(&"sarabun"), "{used:?}");
    assert!(result.clusters.iter().all(|cluster| cluster.primary_face.is_some()));
    assert!(fetched.len() <= 6, "{fetched:?}");

    for (text, weight, files) in [
        ("A नमस्ते क्षण", 400., ["comic-neue-regular", "poppins-regular"]), ("A नमस्ते", 700., ["comic-neue-bold", "poppins-bold"]),
        ("A Բարեւ", 400., ["comic-neue-regular", "handjet"]), ("A ગુજરાતી", 400., ["comic-neue-regular", "shrikhand"]), ("A தமிழ்", 400., ["comic-neue-regular", "oi"]),
    ] {
        let font = FontDescriptor { catalog: Some("comic-neue".into()), weight: Some(weight), ..FontDescriptor::new(vec!["Comic Neue".into()]) };
        let story = Story::plain(text, font, CharStyle::new(0), ParagraphStyle::default(), WritingMode::HorizontalTb).unwrap();
        let (result, fetched) = lay_out(&mut Composer::new(), &Arc::new(story), &library_fonts());
        assert_eq!(fetched, files.map(|file| format!("fonts/{file}.woff2")), "{text}");
        assert!(result.clusters.iter().all(|cluster| cluster.primary_face.is_some()), "{text}");
    }
}

#[test]
fn a_letter_in_a_name_comes_from_a_plain_upright_font_that_has_it() {
    let font = |letter, is_emoji| interface_font(letter, is_emoji).map(|font| (font.file.trim_start_matches("fonts/").to_owned(), font.is_color));
    for (letter, is_emoji, file) in [
        ('😀', true, "noto-color-emoji"), ('⭐', false, "noto-color-emoji"), ('ش', false, "noto-kufi-arabic"), ('न', false, "poppins-regular"), ('ש', false, "open-sans-regular"), ('漢', false, EAST_ASIAN_FONT_FILE),
        ('❤', true, "noto-color-emoji"), ('❤', false, "noto-sans-symbols-2"), ('🇫', true, "eb-garamond-regular"),
    ] { assert_eq!(font(letter, is_emoji).map(|(file, is_color)| (file.trim_end_matches(".woff2").to_owned(), is_color)), Some((file.into(), file == "noto-color-emoji")), "{letter}"); }
    assert_eq!(font('ক', false), None);
}

#[test]
fn spaces_and_letters_built_from_parts_are_drawn_as_the_font_means_them() {
    let fonts = library_fonts();
    let (menu, _) = lay_out(&mut Composer::new(), &shelf("Moon Rag").sample(&FontPick::plain("noto-sans-cjk").seen_in(None)).unwrap(), &fonts);
    let space = &menu.clusters[4];
    assert!((0.2..0.4).contains(&(space.advance[0] / SAMPLE_SIZE)), "{space:?}");
    let (urdu, fetched) = lay_out(&mut Composer::new(), &shelf("خاموش رات").sample(&FontPick::plain("noto-nastaliq-urdu").seen_in(None)).unwrap(), &fonts);
    assert_eq!(fetched, ["fonts/noto-nastaliq-urdu.woff2"]);
    assert!(urdu.clusters.iter().all(|cluster| cluster.primary_face == Some(0)));
}

#[test]
fn an_added_font_gets_its_own_group_and_is_known_again_by_its_file() {
    let bytes = library().font("oi").unwrap().faces[0].packed.as_ref().unwrap();
    let file = std::fs::read(format!("{}/../../assets/fonts/library/{}", env!("CARGO_MANIFEST_DIR"), bytes.file)).unwrap();
    let file: Arc<[u8]> = unpack_font(file).unwrap().into();
    let digest = <[u8; 32]>::try_from(font_digest(file.to_vec()).unwrap()).unwrap();
    let fonts = library_fonts();
    let id = fonts.add(file.clone(), digest).unwrap();
    assert_eq!(id, library_fonts().add(file.clone(), digest).unwrap());
    assert_eq!(fonts.add(file, digest), Some(id.clone()));
    assert!(fonts.add(Arc::from(&b"not a font"[..]), [0; 32]).is_none());
    let own = fonts.known().added;
    let [added] = &*own else { panic!("the same file is one font: {own:?}") };
    let mut shelf = FontShelf::default();
    assert!(shelf.know(&fonts.known()));
    assert!(!shelf.know(&fonts.known()));
    shelf.open(words("Boom"));
    assert_eq!(shelf.groups(&FontMemory::default(), UiLanguage::English)[0].0, FontGroup::Own);
    assert_eq!(shelf.place(Some(&id), &FontMemory::default(), UiLanguage::English), FontGroup::Own);
    assert!(ids(&shelf.search(&added.name, &FontMemory::default(), &Localizer::shared(UiLanguage::English))).contains(&&*id));
    let story = shelf.sample(&FontPick::plain(id.clone()).seen_in(None)).unwrap();
    assert_eq!(shelf.worn(&story.fonts[0]), Some(id));
    assert_eq!(lay_out(&mut Composer::new(), &story, &fonts).1, [""; 0], "an added font needs no file from the app");
}

#[test]
fn every_font_has_words_of_its_own_to_show() {
    for id in listed_fonts() {
        let sample = ready_made_words(id);
        assert!(sample.chars().all(|letter| letter == ' ' || FontShelf::default().covers(id, letter)) || *sample == *shelf("Ab").name(id, UiLanguage::English), "{id}: {sample}");
    }
}

#[test]
fn chinese_characters_inside_korean_text_fall_back_uniformly_to_matching_weight() {
    let mut words = words("한글 言葉山川汉语");
    words.language = Some("ko".into());
    let mut shelf = FontShelf::default();
    shelf.open(words);
    let story = shelf.sample(&FontPick::plain("nanum-gothic").seen_in(None)).unwrap();
    let (result, _) = lay_out(&mut Composer::new(), &story, &library_fonts());
    let catalogs: Vec<_> = result.faces.iter().filter_map(|face| face.descriptor.catalog.as_deref()).collect();
    assert!(catalogs.contains(&"nanum-gothic"), "{catalogs:?}");
    assert!(catalogs.contains(&"noto-sans-cjk"), "{catalogs:?}");
    assert!(!catalogs.contains(&"shippori-antique"), "Korean Hanja must not pull in heavier antique fallback: {catalogs:?}");
    let noto_index = result.faces.iter().position(|face| face.descriptor.catalog.as_deref() == Some("noto-sans-cjk")).unwrap();
    let noto_weight = result.faces[noto_index].axes.iter().find(|(tag, _)| tag.0 == *b"wght").map(|(_, w)| *w);
    assert_eq!(noto_weight, Some(400.0));
    let hanja_start = story.text.find('言').unwrap() as u64;
    for cluster in result.clusters.iter().filter(|c| c.source.base.start >= hanja_start) {
        assert_eq!(cluster.primary_face, Some(noto_index as u64), "every Hanja character uses the same face: {cluster:?}");
    }
}
