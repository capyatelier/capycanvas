use super::*;
use layer_core::tip_masks::encode_tip_png;

fn asset(file: &str, image: &[u8], inverse: bool) -> (u32, u32, Vec<u8>) {
    let archive = build_procreate_archive(|b| vec![
        ("name", b.string("Test")),
        ("shapeInverted", super::super::plist::Value::Real(if inverse { 1. } else { 0. })),
        ("bundledShapePath", b.string("folder/custom.png")),
    ], 100_000);
    let zip = build_zip(&[
        ("Brush.archive", &archive, 0, archive.len() as u64),
        (file, image, 0, image.len() as u64),
    ]);
    let parsed = read_brush_file(&mut Cursor::new(&zip), "tip.brush", None,
        &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    if file == "Grain.png" {
        let SavedBrushTexture::Image { asset } = parsed.manifest.brushes[0].texture.as_ref().unwrap() else { panic!() };
        let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
        let input = stored_paper(id, &parsed.assets[&(BrushAssetKind::Texture, id.into())]).unwrap();
        let [w, h] = input.extent;
        let mut data = vec![0; input.row_bytes()];
        input.rows().read(0, &mut data).unwrap();
        return (w, h, data);
    }
    let SavedBrushTip::Image { asset } = parsed.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
    let id = tip_id_from_asset(asset).unwrap();
    decode_tip_png(&parsed.assets[&(BrushAssetKind::Tip, id.into())]).unwrap()
}

#[test]
fn absent_tip_is_analytic() {
    let b = procreate_brush(Vec::new()).to_snapshot().unwrap();
    assert!(!b.tip.is_mask());
    assert!((b.hardness - 0.92).abs() < 0.00001, "{}", b.hardness);
}

#[test]
fn path_and_basename_reach_the_same_source() {
    let png = encode_tip_png(8, 8, &[91; 64]).unwrap();
    let a = asset("folder/custom.png", &png, false);
    let b = asset("custom.png", &png, false);
    assert_eq!((a.0, a.1), (b.0, b.1));
    assert!(a.2.iter().chain(&b.2).all(|v| *v == 91));
}

#[test]
fn red_with_half_alpha() {
    let png = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,13,73,68,65,84,120,156,99,248,207,192,208,0,0,4,129,1,128,44,85,206,176,0,0,0,0,73,69,78,68,174,66,96,130];
    let (_, _, data) = asset("custom.png", png, false);
    assert_eq!(data[0], 38);
}

#[test]
fn sixteen_bit_grey_drops_the_low_byte() {
    let png = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,16,0,0,0,0,106,238,71,22,0,0,0,11,73,68,65,84,120,156,99,96,252,15,0,1,4,1,1,197,123,212,95,0,0,0,0,73,69,78,68,174,66,96,130];
    let (_, _, data) = asset("custom.png", png, false);
    assert_eq!(data[0], 1);
}

#[test]
fn stretch_and_invert_before_rounding() {
    let png = encode_tip_png(2, 1, &[0, 128]).unwrap();
    for (inverse, expected) in [(false, [0, 1, 64, 128]), (true, [255, 255, 192, 127])] {
        let (w, h, data) = asset("folder/custom.png", &png, inverse);
        assert_eq!([w, h], [256, 256]);
        for row in data.as_chunks::<256>().0 {
            assert_eq!([row[0], row[64], row[127], row[255]], expected);
        }
    }
}

#[test]
fn grain_uses_the_same_stretch() {
    let png = encode_tip_png(2, 1, &[0, 128]).unwrap();
    let (w, h, row) = asset("Grain.png", &png, false);
    assert_eq!([w, h], [256, 256]);
    assert_eq!([row[0], row[64], row[127], row[255]], [0, 1, 64, 128]);
}

#[test]
fn oversized_source_keeps_the_last_interval() {
    let mut assets = BTreeMap::new();
    let mut pixels = vec![0; 1025 * 1025];
    for row in pixels.as_chunks_mut::<1025>().0 {
        row[1024] = 255;
    }
    store_texture_asset(1025, 1025, &pixels, &mut assets, &mut BrushJobBudget::for_process()).unwrap();
    let png = assets.values().next().unwrap();
    let (side, h, data) = asset("custom.png", png, false);
    assert_eq!(side, h);
    assert!([256, 1024].contains(&side), "{side}");
    let last = if side == 1024 { 128 } else { 51 };
    for row in data.chunks_exact(side as usize) {
        assert_eq!(row[row.len() - 1], last);
        assert!(row[..row.len() - 1].iter().all(|v| *v == 0));
    }
}

#[test]
fn named_paths_skip_unrelated_generic_members() {
    let archive = build_procreate_archive(|b| vec![
        ("name", b.string("Named")),
        ("bundledShapePath", b.string("Folder/StockTip.png")),
        ("bundledGrainPath", b.string("Folder/StockPaper.png")),
    ], 100_000);
    let png = encode_tip_png(8, 8, &[91; 64]).unwrap();
    let zip = build_zip(&[
        ("Brush.archive", &archive, 0, archive.len() as u64),
        ("Shape.png", &png, 0, png.len() as u64),
        ("Grain.png", &png, 0, png.len() as u64),
    ]);
    let parsed = read_brush_file(&mut Cursor::new(&zip), "named.brush", None,
        &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let b = &parsed.manifest.brushes[0];
    eprintln!("named paths: {:?} {:?}, {} embedded assets", b.tip, b.texture, parsed.assets.len());
    assert!(parsed.assets.is_empty());
}

#[test]
fn unreadable_tip_uses_mask_substitute() {
    let b = procreate_brush_with_curves(vec![], &[], &[("Shape.png", b"broken")]).to_snapshot().unwrap();
    eprintln!("damaged shape: {:?}", b.tip);
    assert!(b.tip.is_mask());
}

#[test]
fn grain_inverts_the_half_byte_before_rounding() {
    let png = encode_tip_png(2, 1, &[0,128]).unwrap();
    let archive = build_procreate_archive(|b| vec![
        ("name", b.string("Inverted")),
        ("grainOrientation", super::super::plist::Value::Real(0.)),
        ("textureInverted", super::super::plist::Value::Real(1.)),
        ("grainDepth", super::super::plist::Value::Real(1.)),
    ], 100_000);
    let zip = build_zip(&[
        ("Brush.archive", &archive, 0, archive.len() as u64),
        ("Grain.png", &png, 0, png.len() as u64),
    ]);
    let parsed = read_brush_file(&mut Cursor::new(&zip), "inverse.brush", None,
        &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let b = &parsed.manifest.brushes[0];
    let SavedBrushTexture::Image { asset } = b.texture.as_ref().unwrap() else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    let input = stored_paper(id, &parsed.assets[&(BrushAssetKind::Texture, id.into())]).unwrap();
    let mut row = vec![0; input.row_bytes()];
    input.rows().read(0, &mut row).unwrap();
    let invert = b.to_snapshot().unwrap().grain.unwrap().invert;
    let value = if invert { 255 - row[64] } else { row[64] };
    eprintln!("raw {}, invert {invert}, effective {value}", row[64]);
    assert_eq!(value, 255);
}

#[test]
fn distinct_512_sources_keep_their_detail() {
    let archive = build_procreate_archive(|b| vec![("name", b.string("Detail"))], 100_000);
    let read = |reverse| {
        let bytes: Vec<u8> = (0..512*512).map(|x| if (x % 2 == 0) == reverse { 0 } else { 255 }).collect();
        let image = encode_tip_png(512, 512, &bytes).unwrap();
        let zip = build_zip(&[
            ("Brush.archive", &archive, 0, archive.len() as u64),
            ("Shape.png", &image, 0, image.len() as u64),
        ]);
        let parsed = read_brush_file(&mut Cursor::new(&zip), "detail.brush", None,
            &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let b = &parsed.manifest.brushes[0];
        let SavedBrushTip::Image { asset } = b.tip.as_ref().unwrap() else { panic!() };
        let id = tip_id_from_asset(asset).unwrap();
        let (w,h,data) = decode_tip_png(&parsed.assets[&(BrushAssetKind::Tip, id.into())]).unwrap();
        eprintln!("512 input, reverse={reverse}, {w}x{h}, first pair {:?}, {} assets, id {id}",
            &data[..2], parsed.assets.len());
        parsed.assets
    };
    let (a,b) = (read(false), read(true));
    assert!(a != b, "opposite stripe phases collapsed to the same imported asset set");
}

#[test]
fn rgba_mul_before_divide() {
    let png = &[137,80,78,71,13,10,26,10,0,0,0,13,73,72,68,82,0,0,0,1,0,0,0,1,8,6,0,0,0,31,21,196,137,0,0,0,16,73,68,65,84,120,1,1,5,0,250,255,0,2,61,5,100,1,50,0,169,146,3,169,67,0,0,0,0,73,69,78,68,174,66,96,130];
    let (_, _, pixels) = asset("custom.png", png, false);
    let lum = 0.299_f32 * 2. + 0.587 * 61. + 0.114 * 5.;
    let expected = lum * 100. / 255.;
    eprintln!("RGBA [2,61,5,100] multiply first {expected:?}, divide first {:?}, stored {}", lum * (100. / 255.), pixels[0]);
    assert_eq!(pixels[0], expected.round() as u8);
}

#[test]
fn damaged_inverted_grain_remains_distinct() {
    let read = |invert| {
        let b = procreate_brush_with_curves(vec![("grainOrientation", 0.), ("textureInverted", invert),
            ("grainDepth", 1.), ("textureApplication", 0.)], &[], &[("Grain.png", b"broken")]);
        b.to_snapshot().unwrap().grain
    };
    let (normal, inverted) = (read(0.), read(1.));
    eprintln!("damaged grain: normal {normal:?}, inverted {inverted:?}");
    assert_ne!(normal, inverted);
}
