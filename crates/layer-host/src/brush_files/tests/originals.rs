use super::pairs::recipes;
use super::*;
use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};

type Pixels = ([u32; 2], SourceChannels, SampleDepth, Vec<u8>);
type Kept = (BTreeMap<String, Vec<u8>>, Vec<String>);
type Files<'a> = &'a [(&'a str, &'a [u8])];

fn pixels(png: &[u8]) -> Pixels {
    let limits = DecodeLimits { source_bytes: 32 << 20, codec_bytes: 64 << 20, dimension: 4096 };
    let source = read_photo_detailed_with_cancel(Cursor::new(png), limits, &AtomicBool::new(false)).unwrap().source;
    let mut pixels = vec![0; source.row_bytes() * source.extent[1] as usize];
    let mut rows = source.rows();
    for (y, row) in pixels.chunks_mut(source.row_bytes()).enumerate() { rows.read(y as u32, row).unwrap(); }
    (source.extent, source.interpretation.channels, source.interpretation.depth, pixels)
}

fn originals(read: &ReadBrushArchive) -> Vec<Kept> {
    let mut written = Vec::new();
    write_capybrushes(&mut written, &read.imported.pack, |_, name| read.imported.pictures.get(name).cloned().ok_or(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_capybrushes(&mut Cursor::new(written), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    recipes(read).into_iter().map(|recipe| {
        assert!(again.pack.brushes.iter().any(|brush| brush.recipe.read("").as_ref() == Some(&recipe)));
        let Original { images, missing, .. } = recipe.source.unwrap().original;
        (images.into_iter().map(|[id, name]| (id, again.pictures[&name].clone())).collect(), missing)
    }).collect()
}

fn listed(keys: &[&str]) -> SqlValue { SqlValue::Blob(keys.iter().flat_map(|key| [utf16le(key), vec![0; 2]].concat()).collect()) }

fn clip_studio(tips: &[&str], materials: &[(&str, Files)]) -> Vec<u8> {
    let variant = vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(1), listed(tips), listed(&["0:data:paper"]), listed(&["0:data:second"])];
    test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Kept".into()), SqlValue::Int(1)]]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, TextureImage BLOB, DualPatternImageArray BLOB)", vec![variant]),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", materials.iter().map(|(key, files)| vec![SqlValue::Text((*key).into()), SqlValue::Blob(make_tar(files))]).collect()),
    ])
}

fn color_layer() -> Vec<u8> {
    let mut tile = vec![0u8; 5 * 256 * 256];
    tile[1] = 200;
    tile[256 * 256 + 4..256 * 256 + 7].copy_from_slice(&[30, 20, 10]);
    let attribute = layer_psd::clip::test_support::make_offscreen_attr(2, 1, 1, 1, false, 1, 4, false);
    c2f_offscreen_layer(0, attribute, &[Some(psd_format::compression::zip_compress(&tile))])
}

#[test]
fn a_clip_studio_import_keeps_its_original_pictures_under_their_materials() {
    let supplied = lossless_png([3, 2], SourceChannels::Rgba, SampleDepth::U8, &(0..24).map(|v| v * 10).collect::<Vec<_>>()).unwrap();
    let preview = layer_core::tip_masks::encode_tip_png(16, 16, &[40; 256]).unwrap();
    let (drawn, color, mut damaged) = (clip_material_layer(300, 200, 100, 0), color_layer(), clip_material_layer(300, 200, 100, 0));
    let black_rgb = c2f_typed_layer(2, 1, layer_psd::clip::tiles::Packing::Color, |_, _| [0, 0, 0, 255]);
    let ink_only = c2f_typed_layer(2, 1, layer_psd::clip::tiles::Packing::Ink, |x, _| [0, 0, 0, if x == 0 { 180 } else { 0 }]);
    let width_at = damaged.windows(4).position(|w| w == 300u32.to_be_bytes()).unwrap();
    damaged[width_at + 3] = 40;
    let file = clip_studio(&["0:data:supplied", "0:data:drawn", "0:data:damaged", "0:data:absent", "0:data:blackrgb", "0:data:inkonly"], &[
        ("0:data:supplied", &[("data/material_0.png", &supplied)]),
        ("0:data:drawn", &[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &drawn)]),
        ("0:data:damaged", &[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &damaged)]),
        ("0:data:paper", &[("data/material_0.png", &supplied)]),
        ("0:data:second", &[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &color)]),
        ("0:data:blackrgb", &[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &black_rgb)]),
        ("0:data:inkonly", &[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &ink_only)]),
    ]);
    let read = read_sut(&file, "kept.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let (images, missing) = originals(&read).remove(0);
    assert_eq!(missing, ["0:data:damaged", "0:data:absent"]);
    assert_eq!(images.keys().collect::<Vec<_>>(), ["0:data:blackrgb", "0:data:damaged", "0:data:drawn", "0:data:inkonly", "0:data:paper", "0:data:second", "0:data:supplied"]);
    assert_eq!([&images["0:data:supplied"], &images["0:data:paper"], &images["0:data:damaged"]], [&supplied, &supplied, &preview]);
    let ink: Vec<_> = (0..300 * 200).flat_map(|at| [0, if at < 300 * 100 { 255 } else { 0 }]).collect();
    assert_eq!(pixels(&images["0:data:drawn"]), ([300, 200], SourceChannels::GrayAlpha, SampleDepth::U8, ink));
    assert_eq!(pixels(&images["0:data:second"]), ([2, 1], SourceChannels::Rgba, SampleDepth::U8, vec![0, 0, 0, 0, 10, 20, 30, 200]));
    assert_eq!(pixels(&images["0:data:blackrgb"]), ([2, 1], SourceChannels::Rgba, SampleDepth::U8, vec![0, 0, 0, 255, 0, 0, 0, 255]));
    assert_eq!(pixels(&images["0:data:inkonly"]), ([2, 1], SourceChannels::GrayAlpha, SampleDepth::U8, vec![0, 180, 0, 0]));
}

#[test]
fn an_original_picture_that_does_not_fit_is_named_instead_of_failing_the_import() {
    let picture = |grey: u8| lossless_png([64, 64], SourceChannels::Gray, SampleDepth::U8, &(0..4096).map(|at: u32| grey.wrapping_add((at.wrapping_mul(2_654_435_761) >> 24) as u8)).collect::<Vec<_>>()).unwrap();
    let files = [picture(0), picture(90)];
    let file = clip_studio(&["0:data:first", "0:data:other"], &[("0:data:first", &[("data/material_0.png", &files[0])]), ("0:data:other", &[("data/material_0.png", &files[1])])]);
    let read = |budget: &mut BrushJobBudget| read_sut(&file, "kept.sut", None, budget, &AtomicBool::new(false)).unwrap();
    let mut whole = BrushJobBudget::for_process();
    assert_eq!(originals(&read(&mut whole))[0].0.len(), 2);
    let (images, missing) = originals(&read(&mut BrushJobBudget::for_process().with_max_bytes(whole.used_bytes - 1))).remove(0);
    assert_eq!(images.keys().collect::<Vec<_>>(), ["0:data:first"]);
    assert_eq!(missing, ["0:data:other", "0:data:paper", "0:data:second"]);
}

#[test]
fn a_photoshop_import_keeps_its_original_pictures_under_their_ids() {
    let sample = |id: &str, width, depth, data: Vec<u8>| AbrSample { id: id.into(), width, height: 2, depth, data };
    let fine = [0x01, 0x02, 0xff, 0x00, 0x80, 0x40, 0x00, 0x01];
    let samples = [sample("$tip", 600, 8, (0..1200).map(|v| (v % 251) as u8).collect()), sample("$fine", 2, 16, fine.to_vec())];
    let pattern = |id: &str, mode, depth, palette, channels: &[&[u8]], alpha: Option<&[u8]>| PsdPattern {
        mode, width: 2, height: 1, name: id.into(), id: id.into(), palette, depth, channels: channels.iter().map(|plane| plane.to_vec()).collect(), alpha: alpha.map(<[u8]>::to_vec),
    };
    let palette: Vec<_> = (0..768).map(|v| (v / 3 + v % 3) as u8).collect();
    let patterns = [
        pattern("gray", 1, 8, None, &[&[7, 9]], Some(&[255, 40])),
        pattern("color", 3, 16, None, &[&[1, 2, 3, 4], &[5, 6, 7, 8], &[9, 10, 11, 12]], None),
        pattern("indexed", 2, 8, Some(palette), &[&[3, 100]], None),
        pattern("print", 4, 8, None, &[&[1, 2], &[3, 4], &[5, 6], &[7, 8]], None),
    ];
    let preset = |tip: &str, texture: &str| Descriptor::new("brushPreset").with("Nm  ", txt(texture))
        .with("Brsh", Value::Descriptor(Descriptor::new("sampledBrush").with("Dmtr", unit_f(b"#Pxl", 40.0)).with("sampledData", txt(tip))))
        .with("dualBrush", Value::Descriptor(Descriptor::new("dualBrush").with("useDualBrush", Value::Boolean(false)).with("Brsh", Value::Descriptor(Descriptor::new("sampledBrush").with("sampledData", txt("$fine"))))))
        .with("useTexture", Value::Boolean(true)).with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt(texture))));
    let presets = ["gray", "color", "indexed", "print", "lost"].map(|texture| preset("$tip", texture));
    let file = write_v6_folders(2, &samples, &patterns, &presets, &vec![vec![]; presets.len()], true).unwrap();
    let read = |file: &[u8]| originals(&read_abr(file, "kept.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap());
    let kept = read(&file);
    let (gray, rgb) = (SourceChannels::Gray, SourceChannels::Rgb);
    for (images, _) in &kept {
        assert_eq!(pixels(&images["$tip"]), ([600, 2], gray, SampleDepth::U8, samples[0].data.clone()));
        assert_eq!(pixels(&images["$fine"]), ([2, 2], gray, SampleDepth::U16, vec![0x02, 0x01, 0x00, 0xff, 0x40, 0x80, 0x01, 0x00]));
    }
    assert_eq!(pixels(&kept[0].0["gray"]), ([2, 1], SourceChannels::GrayAlpha, SampleDepth::U8, vec![7, 255, 9, 40]));
    assert_eq!(pixels(&kept[1].0["color"]), ([2, 1], rgb, SampleDepth::U16, vec![2, 1, 6, 5, 10, 9, 4, 3, 8, 7, 12, 11]));
    assert_eq!(pixels(&kept[2].0["indexed"]), ([2, 1], rgb, SampleDepth::U8, vec![3, 4, 5, 100, 101, 102]));
    assert_eq!(kept.iter().map(|(images, missing)| (images.len(), missing.join(" "))).collect::<Vec<_>>(), [(3, String::new()), (3, String::new()), (3, String::new()), (2, "print".into()), (2, "lost".into())]);

    let old = LegacyBrush { name: "Old".into(), spacing: 20, anti_alias: true, tip: LegacyTip::Sampled(sample("", 4, 8, vec![0, 255, 255, 0, 0, 128, 128, 0])) };
    let kept = read(&write_v12(2, &[old], true).unwrap());
    assert_eq!(pixels(&kept[0].0["sample 1"]), ([4, 2], gray, SampleDepth::U8, vec![0, 255, 255, 0, 0, 128, 128, 0]));
}

#[test]
fn procreate_drops_originals_before_brushes_when_job_memory_is_tight() {
    let cancel = AtomicBool::new(false);
    let mk_tip = |seed: u8| {
        let mut s = u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let px: Vec<u8> = (0..64 * 64).map(|_| {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17; s as u8
        }).collect();
        lossless_png([64, 64], SourceChannels::Gray, SampleDepth::U8, &px).unwrap()
    };
    let (t1, t2, t3) = (mk_tip(11), mk_tip(73), mk_tip(199));
    let b1 = build_procreate_archive(|b| vec![("name", b.string("One"))], 100_000);
    let b2 = build_procreate_archive(|b| vec![("name", b.string("Two"))], 100_000);
    let b3 = build_procreate_archive(|b| vec![("name", b.string("Three"))], 100_000);
    let plist = b"<plist><dict><key>name</key><string>Originals First</string><key>brushes</key><array>\
        <string>a</string><string>b</string><string>c</string>\
        </array></dict></plist>";
    let archive = build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("a/Brush.archive", &b1, 0, b1.len() as u64),
        ("a/Shape.png", &t1, 0, t1.len() as u64),
        ("b/Brush.archive", &b2, 0, b2.len() as u64),
        ("b/Shape.png", &t2, 0, t2.len() as u64),
        ("c/Brush.archive", &b3, 0, b3.len() as u64),
        ("c/Shape.png", &t3, 0, t3.len() as u64),
    ]);

    let mut full = BrushJobBudget::for_process();
    let full_read = read_procreate(&mut Cursor::new(&archive), "orig.brushset", &mut full, &cancel).unwrap();
    let full_originals = originals(&full_read);
    assert_eq!(full_originals.len(), 3);
    assert!(full_originals.iter().all(|(imgs, miss)| imgs.contains_key("shape") && miss.is_empty()));

    let mut tight = BrushJobBudget::for_process().with_max_bytes(full.used_bytes - 1);
    let tight_read = read_procreate(&mut Cursor::new(&archive), "orig.brushset", &mut tight, &cancel).unwrap();
    let names: Vec<&str> = tight_read.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["One", "Two", "Three"]);
    assert!(tight_read.notes.is_empty(), "dropping originals emits no notice: {:?}", tight_read.notes);
    let kept = originals(&tight_read);
    assert_eq!(kept[0].0.keys().collect::<Vec<_>>(), ["shape"]);
    assert!(kept[0].1.is_empty());
    assert_eq!(kept[1].0.keys().collect::<Vec<_>>(), ["shape"]);
    assert!(kept[1].1.is_empty());
    assert!(kept[2].0.is_empty());
    assert_eq!(kept[2].1, ["shape"]);
}
