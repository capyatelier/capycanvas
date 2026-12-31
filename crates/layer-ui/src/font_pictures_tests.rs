use super::*;
use crate::fonts::{FontWords, tests::{MENU_FONT_FILE, fetch_all}};
use std::path::PathBuf;

fn draw(story: &Arc<Story>, width: f32, fonts: &LibraryFonts) -> FontPicture {
    loop {
        match draw_font_picture(story, width, fonts) {
            FontPictureReply::Ready(picture) => return picture,
            FontPictureReply::WaitsForFonts => assert!(!fetch_all(fonts).is_empty()),
            FontPictureReply::Nothing => panic!("nothing to draw"),
        }
    }
}
fn sample(font: &str, words: &str) -> Arc<Story> {
    let mut shelf = FontShelf::default();
    shelf.open(FontWords { text: words.into(), typed: true, ..FontWords::default() });
    shelf.sample(&FontPick::plain(font).seen_in(None)).unwrap()
}
fn ink_width(picture: &FontPicture) -> usize {
    let columns = picture.extent[0] as usize;
    (0..columns).rev().find(|x| picture.alpha.chunks_exact(columns).any(|row| row[*x] > 40)).map_or(0, |x| x + 1)
}
fn ready_made(font: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/font-previews").join(format!("{font}.webp"))
}
fn listed() -> impl Iterator<Item = &'static str> { crate::fonts::listed_fonts().map(String::as_str).collect::<std::collections::BTreeSet<_>>().into_iter() }

#[test]
fn long_words_shrink_and_then_end_at_a_word() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    let natural = draw(&sample("open-sans", "Look out!"), 300., &fonts);
    assert_eq!(natural.extent[1], (FONT_PICTURE_HEIGHT * FONT_PICTURE_SCALE) as u32);
    let half = natural.extent[0] as f32 / FONT_PICTURE_SCALE;
    let shrunk = draw(&sample("open-sans", "Look out!"), half * 0.8, &fonts);
    assert!((ink_width(&shrunk) as f32 / ink_width(&natural) as f32 - 0.8).abs() < 0.02);
    for (font, words) in [("open-sans", "Look out, the whole building is coming down on top of us"), ("shippori-antique", "逃げろ！ビルが崩れてくるぞ、早く外に出るんだ、急げ"), ("noto-kufi-arabic", "ليلة هادئة في المدينة القديمة تحت ضوء القمر البعيد")] {
        let story = sample(font, words);
        let picture = draw(&story, 150., &fonts);
        assert!(picture.extent[0] <= 302 && ink_width(&picture) > 210, "{font}: {} of {}", ink_width(&picture), picture.extent[0]);
        assert!(picture.alpha.iter().any(|value| *value > 200));
    }
    let one_word = draw(&sample("open-sans", &"w".repeat(48)), 150., &fonts);
    assert!(one_word.extent[0] <= 302 && ink_width(&one_word) > 210);
}

#[test]
fn a_picture_waits_for_its_own_font_only() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    assert_eq!(draw_font_picture(&sample("bangers", "Boom"), 200., &fonts), FontPictureReply::WaitsForFonts);
    assert_eq!(fetch_all(&fonts).len(), 1);
    assert!(matches!(draw_font_picture(&sample("bangers", "Boom"), 200., &fonts), FontPictureReply::Ready(_)));
}

#[test]
fn a_font_whose_letters_are_pictures_shows_them_in_shades() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    let font = fonts.add(include_bytes!("../../layer-text/tests/fonts/bitmap-emoji.ttf")[..].into(), [7; 32]).unwrap();
    let mut shelf = FontShelf::default();
    shelf.know(&fonts.known());
    shelf.open(FontWords { text: "😀😀".into(), typed: true, ..FontWords::default() });
    let story = shelf.sample(&FontPick::plain(font).seen_in(None)).unwrap();
    let natural = draw(&story, 300., &fonts);
    let yellow = 1. - (1. - LIGHTEST_SHADE) * (0.299 + 0.587 * 220. / 255.);
    assert_eq!(natural.alpha.iter().max(), Some(&((yellow * 255.).round() as u8)));
    assert!(ink_width(&natural) + 2 >= natural.extent[0] as usize && ink_width(&natural) > 90, "{:?}", natural.extent);
    let shrunk = draw(&story, natural.extent[0] as f32 / FONT_PICTURE_SCALE * 0.8, &fonts);
    assert!((ink_width(&shrunk) as f32 / ink_width(&natural) as f32 - 0.8).abs() < 0.03);
}

#[test]
#[ignore = "writes assets/font-previews"]
fn write_ready_made_font_pictures() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    std::fs::create_dir_all(ready_made("").parent().unwrap()).unwrap();
    for font in listed() {
        let picture = draw(&ready_made_story(font).unwrap(), READY_MADE_WIDTH, &fonts);
        let pixels: Vec<u8> = picture.alpha.iter().flat_map(|alpha| [255, 255, 255, *alpha]).collect();
        std::fs::write(ready_made(font), layer_render_wgpu::bundled_preview_webp(picture.extent[0], picture.extent[1], &pixels).unwrap()).unwrap();
    }
}

#[test]
fn every_listed_font_ships_its_own_ready_made_picture() {
    let fonts = LibraryFonts::new(MENU_FONT_FILE);
    let mut pictures: Vec<String> = std::fs::read_dir(ready_made("").parent().unwrap()).unwrap()
        .map(|entry| entry.unwrap().path().file_stem().unwrap().to_str().unwrap().to_owned()).collect();
    pictures.sort();
    assert_eq!(pictures, listed().collect::<Vec<_>>());
    let mut total = 0;
    for font in listed() {
        let bytes = std::fs::read(ready_made(font)).unwrap();
        total += bytes.len();
        let (extent, pixels) = layer_color::photo::decode_rgba8_webp(&bytes).unwrap();
        let fresh = draw(&ready_made_story(font).unwrap(), READY_MADE_WIDTH, &fonts);
        assert_eq!(extent, fresh.extent, "{font}: run write_ready_made_font_pictures");
        let difference: u64 = pixels.as_chunks::<4>().0.iter().zip(&fresh.alpha).map(|(pixel, alpha)| u64::from(pixel[3].abs_diff(*alpha))).sum();
        assert!(difference <= fresh.alpha.len() as u64, "{font}: run write_ready_made_font_pictures");
    }
    assert!(total < 700_000, "{total} bytes");
}
