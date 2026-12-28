use font_library::{Found, Stated, library};

fn find(name: &str) -> Found {
    library().find(name, Stated::default()).unwrap_or_else(|| panic!("nothing answers {name}"))
}

fn answer(name: &str) -> (&str, f32, f32, bool) {
    let found = find(name);
    (&found.font.id, found.style.weight, found.style.width, found.style.italic)
}

#[test]
fn every_name_in_the_import_table_finds_its_font() {
    for row in library().stand_ins() {
        assert!(library().font(&row.family).is_some(), "{} stands in for {}", row.family, row.original);
        assert!((1..=4).contains(&row.fit), "{}", row.original);
        for name in &row.names {
            let found = find(name);
            assert_eq!(found.font.id, row.family, "{name}");
            assert!(found.stand_in.is_none_or(|other| (other.weight, other.width, &other.region) == (row.weight, row.width, &row.region)), "{name}");
        }
    }
}

#[test]
fn every_name_of_our_fonts_finds_that_font_and_style() {
    for font in &library().fonts {
        for name in [&font.name].into_iter().chain(font.local.values()).chain(&font.also) {
            assert_eq!(find(name).font.id, font.id, "{name}");
        }
        for face in &font.faces {
            assert_eq!(find(&face.family).font.id, font.id, "{}", face.family);
            let found = find(&face.postscript);
            assert_eq!((&found.font.id, found.drawn().face.postscript.as_str()), (&font.id, face.postscript.as_str()));
            for instance in &face.instances {
                let drawn = find(&instance.postscript).drawn();
                assert_eq!(drawn.face.postscript, face.postscript, "{}", instance.postscript);
                assert!(instance.axes.iter().all(|(tag, value)| drawn.axes.get(tag).is_none_or(|drawn| drawn == value)), "{}", instance.postscript);
            }
        }
    }
}

#[test]
fn letter_case_spaces_and_wide_letters_make_no_difference() {
    for (one, other) in [
        ("ＭＳ ゴシック", "MS ゴシック"),
        ("Comic Sans MS", "comicsansms"),
        ("HelveticaNeue-Bold", "Helvetica Neue Bold"),
        ("Roboto-Bold", "ROBOTO BOLD"),
        ("Bebas Neue", "ＢｅｂａｓＮｅｕｅ"),
    ] {
        assert_eq!(answer(one), answer(other), "{one} and {other}");
    }
}

#[test]
fn a_whole_name_wins_over_a_name_with_its_last_word_cut() {
    assert_eq!(answer("Arial Black"), ("montserrat", 900.0, 100.0, false));
    assert_eq!(answer("Arial Narrow"), ("arimo", 400.0, 82.0, false));
    assert_eq!(answer("Arial"), ("arimo", 400.0, 100.0, false));
    assert_ne!(find("ModernLoveCaps").stand_in, find("ModernLove").stand_in);
}

#[test]
fn style_words_choose_weight_width_and_slant() {
    for (name, weight, width, italic) in [
        ("Arial-BoldItalicMT", 700.0, 100.0, true),
        ("MyriadPro-Cond", 400.0, 75.0, false),
        ("MyriadPro-BoldCond", 700.0, 75.0, false),
        ("AcuminProExtraCond-Bold", 700.0, 62.5, false),
        ("MyriadPro-BoldIt", 700.0, 100.0, true),
        ("MyriadPro-BlackSemiCn", 900.0, 87.5, false),
        ("MyriadPro-SemiCondensed", 400.0, 87.5, false),
        ("MyriadPro-SemiExpanded", 400.0, 112.5, false),
        ("OpenSans-CondensedBold", 700.0, 75.0, false),
        ("BarlowCondensed-SemiBold", 600.0, 75.0, false),
        ("TektonPro-BoldExt", 700.0, 125.0, false),
        ("SnellRoundhand-Black", 900.0, 100.0, false),
        ("LithosPro-Black", 900.0, 100.0, false),
        ("SourceHanSerif-Heavy", 900.0, 100.0, false),
        ("Franklin Gothic Heavy", 900.0, 100.0, false),
        ("RodinPro-DB", 600.0, 100.0, false),
        ("FOT-ニューロダン Pro EB", 800.0, 100.0, false),
        ("RodinPro-B", 700.0, 100.0, false),
        ("GenSenRounded-H", 900.0, 100.0, false),
        ("OPPOSans-R", 400.0, 100.0, false),
        ("Ming-Lt-HKSCS-UNI-H", 400.0, 100.0, false),
        ("GillSans-UltraBold", 900.0, 100.0, false),
        ("GillSansMT-Condensed", 400.0, 100.0, false),
        ("CloisterBlack-Light", 400.0, 100.0, false),
        ("Poppins-SemiBoldItalic", 600.0, 100.0, true),
        ("PlayfairDisplay-ExtraBold", 800.0, 100.0, false),
    ] {
        let found = find(name);
        assert_eq!((found.style.weight, found.style.width, found.style.italic), (weight, width, italic), "{name}");
    }
}

#[test]
fn the_file_wins_over_the_name_and_the_table_over_both() {
    let stated = Stated { weight: Some(300.0), width: Some(90.0), italic: Some(true) };
    let found = library().find("Arial-BoldMT", stated).unwrap();
    assert_eq!((found.style.weight, found.style.width, found.style.italic), (300.0, 90.0, true));
    let found = library().find("Cooper Black", stated).unwrap();
    assert_eq!((found.font.id.as_str(), found.style.weight), ("fraunces", 900.0));
    assert_eq!((found.style.axes["SOFT"], found.style.axes["opsz"]), (100.0, 9.0));
}

#[test]
fn a_stand_in_is_as_heavy_as_the_original() {
    for (name, weight) in [
        ("HiraKakuProN-W3", 400.0),
        ("HiraKakuProN-W6", 700.0),
        ("Hiragino Kaku Gothic ProN", 400.0),
        ("HiraginoSans-W1", 200.0),
        ("HiraginoSans-W3", 400.0),
        ("HiraginoSans-W6", 700.0),
        ("HiraMinProN-W3", 400.0),
        ("HiraMaruProN-W4", 500.0),
        ("HeiseiMinStd-W3", 400.0),
    ] {
        assert_eq!(find(name).style.weight, weight, "{name}");
    }
    let stated = |weight| library().find("Hiragino Mincho ProN", Stated { weight: Some(weight), ..Stated::default() }).unwrap().style.weight;
    assert_eq!([300.0, 400.0, 600.0, 700.0].map(stated), [400.0, 400.0, 700.0, 700.0]);
}

#[test]
fn maker_marks_are_dropped_last() {
    assert_eq!(answer("FOT-ComicNeue Std Bold"), ("comic-neue", 700.0, 100.0, false));
    assert_eq!(answer("Helvetica LT Std"), answer("Helvetica"));
    assert!(library().find("Nobody Knows This Font", Stated::default()).is_none());
}

#[test]
fn a_style_the_font_lacks_is_drawn() {
    let single = find("SnellRoundhand-Black").drawn();
    assert!(single.thicken && single.axes.is_empty());
    let variable = find("Montserrat Black").drawn();
    assert!(!variable.thicken && variable.axes["wght"] == 900.0);
    assert!(find("HGMinchoE").drawn().thicken);
    let narrow = find("Bangers-CondensedItalic").drawn();
    assert!(narrow.lean && narrow.stretch == 0.75);
    assert_eq!(find("Comic Neue Light Italic").drawn().face.postscript, "ComicNeue-LightItalic");
    assert_eq!(find("Copperplate CC").drawn().face.postscript, "CopperplateCCHeavy");
}
