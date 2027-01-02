mod originals;
mod pairs;
#[cfg(not(target_arch = "wasm32"))]
mod procreate_preview;
use super::sqlite::{Value as SqlValue, test_database};
use super::*;
use layer_core::authored::PortableId;
use layer_core::tip_masks::{decode_tip_png, tip_id_from_asset};
use layer_core::{BrushBlendMode, BrushTaper, BrushTipOrder, DefaultBrushPreset, GrainBlendMode, GrainPlacement, TaperMode};
use layer_ui::brush_pack::{
    BrushArchiveKind, BrushArchiveManifest, BrushImportNote, BrushImportRefusal, PackBrush,
    PackSet, PortableBrushRef, PortableSetRef,
};
use layer_ui::paper_library::{BrushAssetKind, stored_paper};
use layer_ui::{PenInput, SavedBrushTexture, SavedBrushTip};
use psd_format::abr::{AbrSample, LegacyBrush, LegacyTip, write_v12, write_v6_folders};
use psd_format::descriptor::{Descriptor, Id, UnicodeString, Value};
use psd_format::patterns::PsdPattern;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

pub(super) fn as_recipe(brush: &layer_core::BrushSnapshot) -> layer_core::recipe::Recipe {
    layer_core::recipe::from_snapshot(brush, &"0".repeat(32), "", layer_core::recipe::Tool::Brush, &layer_ui::brush_recipes::picture_name).recipe
}

fn unit_f(u: &[u8; 4], v: f64) -> Value { Value::UnitFloat { unit: *u, value: v } }
fn txt(s: &str) -> Value { Value::Text(UnicodeString::new_nul(s)) }
fn en(t: &str, v: &str) -> Value { Value::Enumerated { type_id: Id::new(t), value: Id::new(v) } }

fn brvr(ctrl: i32, jitter: f64, min: f64) -> Value {
    Value::Descriptor(
        Descriptor::new("brVr")
            .with("bVTy", Value::Integer(ctrl))
            .with("jitter", unit_f(b"#Prc", jitter))
            .with("Mnm ", unit_f(b"#Prc", min)),
    )
}

fn independent_v6_check(bytes: &[u8]) -> Option<(u16, usize, usize, bool)> {
    if bytes.len() < 16 { return None; }
    let ver = u16::from_be_bytes([bytes[0], bytes[1]]);
    let sub = u16::from_be_bytes([bytes[2], bytes[3]]);
    if !(6..=10).contains(&ver) || !matches!(sub, 1 | 2) { return None; }
    let (mut at, mut samples, mut has_desc, mut has_phry) = (4usize, 0usize, false, false);
    while at + 12 <= bytes.len() {
        if &bytes[at..at + 4] != b"8BIM" { break; }
        let key = &bytes[at + 4..at + 8];
        let len = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().ok()?) as usize;
        let data = bytes.get(at + 12..at + 12 + len)?;
        let pad = (4 - len % 4) % 4;
        at += 12 + len + pad.min(bytes.len().saturating_sub(at + 12 + len));
        match key {
            b"samp" => {
                let mut sp = 0usize;
                while sp + 4 <= data.len() {
                    let slen = u32::from_be_bytes(data[sp..sp + 4].try_into().ok()?) as usize;
                    if slen == 0 { break; }
                    let spadded = slen.div_ceil(4) * 4;
                    if sp + 4 + slen > data.len() { return None; }
                    let entry = &data[sp + 4..sp + 4 + slen];
                    let skip = if sub == 1 { 10 } else { 264 };
                    if entry.first().copied() != Some(36) || entry.len() < 37 + skip + 19 { return None; }
                    let b = &entry[37 + skip..];
                    let top = i32::from_be_bytes(b[0..4].try_into().ok()?);
                    let left = i32::from_be_bytes(b[4..8].try_into().ok()?);
                    let bottom = i32::from_be_bytes(b[8..12].try_into().ok()?);
                    let right = i32::from_be_bytes(b[12..16].try_into().ok()?);
                    if top != 0 || left != 0 || bottom <= 0 || right <= 0 || bottom > 512 || right > 512 { return None; }
                    samples += 1;
                    sp += 4 + spadded.min(data.len() - (sp + 4));
                }
            }
            b"desc" => has_desc = data.windows(11).any(|w| w == b"brushPreset"),
            b"phry" => has_phry = data.windows(9).any(|w| w == b"hierarchy"),
            _ => {}
        }
    }
    has_desc.then_some((ver, samples, usize::from(has_desc), has_phry))
}

#[test]
fn abr_reads_legacy_v6_10_polarity_rotation_downsample_patterns_folders_and_notes() {
    let cancel = AtomicBool::new(false);
    let legacy = write_v12(2, &[
        LegacyBrush { name: String::new(), spacing: 35, anti_alias: true, tip: LegacyTip::Computed { diameter: 48, hardness: 75, angle: 30, roundness: 60 } },
        LegacyBrush { name: "Ink Tip".into(), spacing: 20, anti_alias: false, tip: LegacyTip::Sampled(AbrSample { id: String::new(), width: 4, height: 2, depth: 8, data: vec![0, 255, 255, 0, 0, 128, 128, 0] }) },
    ], true).unwrap();
    assert_eq!(classify_prefix(&legacy, "legacy.bin"), PrefixClass::BrushArchive);
    let res = read_abr(&legacy, "legacy.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(res.manifest.brushes.len(), 2);
    let comp = &res.manifest.brushes[0];
    assert_eq!(comp.settings.get("size"), Some(&48.0));
    assert_eq!(comp.settings.get("spacing"), Some(&0.35));
    assert!((comp.settings["angle"] - (-30.0f32.to_radians())).abs() < 1e-5);
    let samp = &res.manifest.brushes[1];
    assert_eq!(samp.name, "Ink Tip");
    assert_eq!(samp.settings.get("anti_aliasing"), Some(&0.0));
    let SavedBrushTip::Image { asset, .. } = samp.tip.as_ref().unwrap() else { panic!("expected sampled tip") };
    let tip_id = tip_id_from_asset(asset).unwrap();
    let (tw, th, tpx) = decode_tip_png(&res.assets[&(BrushAssetKind::Tip, tip_id.into())]).unwrap();
    assert_eq!((tw, th), (4, 4));
    assert_eq!(tpx[4 + 1], 255);
    assert_eq!(tpx[0], 0);

    let big_w = 1200u32;
    let big_h = 600u32;
    let big_sample = AbrSample { id: "big-tip".into(), width: big_w, height: big_h, depth: 8, data: vec![240; (big_w * big_h) as usize] };
    let pat = PsdPattern {
        mode: 3, width: 16, height: 8, name: "Canvas".into(), id: "pat-canvas".into(), palette: None, depth: 8,
        channels: vec![vec![200; 128], vec![100; 128], vec![50; 128]], alpha: None,
    };
    let p1 = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Painter"))
        .with("Brsh", Value::Descriptor(
            Descriptor::new("sampledBrush")
                .with("Dmtr", unit_f(b"#Pxl", 900.0))
                .with("Angl", unit_f(b"#Ang", 45.0))
                .with("Rndn", unit_f(b"#Prc", 80.0))
                .with("Spcn", unit_f(b"#Prc", 18.0))
                .with("sampledData", txt("big-tip")),
        ))
        .with("usePaintDynamics", Value::Boolean(true))
        .with("prVr", brvr(2, 0.0, 20.0))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("pat-canvas"))))
        .with("textureDepth", unit_f(b"#Prc", 70.0))
        .with("TxtC", Value::Boolean(true))
        .with("textureBlendMode", en("BlnM", "Hght"))
        .with("dualBrush", Value::Descriptor(Descriptor::new("dualBrush").with("useDualBrush", Value::Boolean(true))))
        .with("toolOptions", Value::Descriptor(
            Descriptor::new("PbTl").with("Opct", unit_f(b"#Prc", 85.0)).with("flow", unit_f(b"#Prc", 60.0)).with("Md  ", en("BlnM", "colorBurn")),
        ));
    let p_missing_tip = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Ghost"))
        .with("Brsh", Value::Descriptor(Descriptor::new("sampledBrush").with("sampledData", txt("absent"))));
    let p_missing_pat = Descriptor::new("brushPreset")
        .with("Nm  ", txt("NoTex"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("gone-pat"))))
        .with("useScatter", Value::Boolean(true))
        .with("scatterDynamics", brvr(5, 20.0, 0.0));
    let folders = vec![vec!["Inks".into(), "Heavy".into()], vec!["Inks".into()], vec![]];
    let v6 = write_v6_folders(2, &[big_sample], &[pat], &[p1, p_missing_tip, p_missing_pat], &folders, true).unwrap();
    let parsed = read_abr(&v6, "studio.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(parsed.manifest.brushes.len(), 2);
    assert_eq!(parsed.manifest.sets.len(), 1);
    assert_eq!(parsed.manifest.sets[0].name, "Inks / Heavy");
    let b0 = &parsed.manifest.brushes[0];
    assert_eq!(b0.settings.get("size"), Some(&900.0));
    assert!((b0.settings["spacing"] - 0.18 * 0.8).abs() < 1e-5);
    assert!((b0.settings["flow@pressure"] - 0.8).abs() < 1e-5);
    assert_eq!(b0.settings.get("blend_mode"), Some(&(BrushBlendMode::ColorBurn as u8 as f32)));
    assert_eq!(b0.settings.get("grain_mode"), Some(&(GrainBlendMode::Height as u8 as f32)));
    assert_eq!(b0.settings.get("grain_placement"), Some(&(GrainPlacement::CanvasFixed as u8 as f32)));
    let SavedBrushTip::Image { asset: big_tip_asset, .. } = b0.tip.as_ref().unwrap() else { panic!() };
    let (dw, dh, _) = decode_tip_png(&parsed.assets[&(BrushAssetKind::Tip, tip_id_from_asset(big_tip_asset).unwrap().into())]).unwrap();
    assert_eq!((dw, dh), (1024, 1024));
    let SavedBrushTexture::Image { asset: tex_asset, .. } = b0.texture.as_ref().unwrap() else { panic!() };
    let tex_img = stored_paper(layer_core::paper::paper_id_from_asset(tex_asset).unwrap(), &parsed.assets[&(BrushAssetKind::Texture, layer_core::paper::paper_id_from_asset(tex_asset).unwrap().into())]).unwrap();
    assert_eq!(tex_img.extent, [16, 8]);
    assert!(parsed.notes.contains(&BrushImportNote::TipsScaledDown));
    assert!(parsed.notes.contains(&BrushImportNote::SecondBrushMissing { brush: "Painter".into() }));
    assert!(parsed.notes.contains(&BrushImportNote::AbrMissingTips { count: 1 }));
    assert!(parsed.notes.contains(&BrushImportNote::AbrMissingTextures { count: 1 }));
    assert!(parsed.notes.contains(&BrushImportNote::AbrUnsupportedDynamics), "a scatter driven by an unsupported control must say so");
    assert_eq!(parsed.manifest.brushes[1].settings.get("scatter_across"), Some(&0.1));
}

#[test]
fn imported_tips_keep_up_to_1024_px_and_cap_brushes_with_more_than_four_tips() {
    let cancel = AtomicBool::new(false);
    let comb = |side: u32| -> Vec<u8> {
        (0..side as usize).flat_map(|_| (0..side as usize).map(|x| if x % 2 == 0 { 255 } else { 0 })).collect()
    };
    let sut_pattern = |names: &[&str]| {
        names.iter().fold(vec![0u8; 6], |blob, name| [blob, utf16le(&format!("0:data:{name}")), vec![0, 0]].concat())
    };
    let sut_material = |side: u32, ink: &[u8]| {
        let paper: Vec<u8> = ink.iter().map(|v| 255 - v).collect();
        if side <= 1024 {
            layer_core::tip_masks::encode_tip_png(side, side, &paper).unwrap()
        } else {
            lossless_png([side, side], SourceChannels::Gray, SampleDepth::U8, &paper).unwrap()
        }
    };
    let read_tip = |read: &ReadBrushArchive, asset: &str| {
        let id = tip_id_from_asset(asset).unwrap();
        decode_tip_png(&read.assets[&(BrushAssetKind::Tip, id.into())]).unwrap()
    };

    for side in [511u32, 512, 513, 1024, 2048] {
        let expected_side = side.min(1024);
        let expect_note = side > 1024;
        let pixels = comb(side);

        let sample = AbrSample { id: "comb".into(), width: side, height: side, depth: 8, data: pixels.clone() };
        let preset = Descriptor::new("brushPreset")
            .with("Nm  ", txt("Comb"))
            .with("Brsh", Value::Descriptor(
                Descriptor::new("sampledBrush")
                    .with("Dmtr", unit_f(b"#Pxl", f64::from(side)))
                    .with("sampledData", txt("comb")),
            ));
        let abr = write_v6_folders(2, &[sample], &[], &[preset], &[vec![]], true).unwrap();
        let parsed = read_abr(&abr, "comb.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        let SavedBrushTip::Image { asset, .. } = parsed.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
        let (w, h, got) = read_tip(&parsed, asset);
        assert_eq!((w, h), (expected_side, expected_side), "abr {side}");
        assert_eq!(parsed.notes.contains(&BrushImportNote::TipsScaledDown), expect_note, "abr {side}");
        if !expect_note {
            assert_eq!(got, pixels, "abr {side} must keep 1-pixel comb lines");
        }

        let png = sut_material(side, &pixels);
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Comb".into()), SqlValue::Int(1)]]),
            (
                "Variant",
                "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
                vec![vec![SqlValue::Int(1), SqlValue::Real(f64::from(side)), SqlValue::Int(1), SqlValue::Blob(sut_pattern(&["comb"]))]],
            ),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:comb".into()), SqlValue::Blob(png)]]),
        ]);
        let parsed = read_sut(&db, "comb.sut", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
        let SavedBrushTip::Image { asset, .. } = parsed.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
        let (w, h, got) = read_tip(&parsed, asset);
        assert_eq!((w, h), (expected_side, expected_side), "sut {side}");
        assert_eq!(parsed.notes.contains(&BrushImportNote::TipsScaledDown), expect_note, "sut {side}");
        if !expect_note {
            assert_eq!(got, pixels, "sut {side} must keep 1-pixel comb lines");
        }
    }

    let comb_1024 = comb(1024);
    let comb_513 = comb(513);
    let mat_specs = [("t0", 1024u32), ("t1", 513), ("t2", 513), ("t3", 513), ("t4", 513)];
    let mat_names = ["t0", "t1", "t2", "t3", "t4"];
    let materials: Vec<Vec<SqlValue>> = mat_specs.iter().enumerate().map(|(i, &(name, side))| {
        let mut ink = if side == 1024 { comb_1024.clone() } else { comb_513.clone() };
        ink[0] = (i as u8).saturating_mul(40);
        vec![SqlValue::Text(format!("0:data:{name}")), SqlValue::Blob(sut_material(side, &ink))]
    }).collect();

    let four_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Four".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Blob(sut_pattern(&mat_names[..4]))]],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", materials[..4].to_vec()),
    ]);
    let four = read_sut(&four_db, "four.sut", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert!(!four.notes.contains(&BrushImportNote::TipsScaledDown));
    let SavedBrushTip::Images { assets, .. } = four.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
    assert_eq!(assets.len(), 4);
    for (idx, (asset, &(_, side))) in assets.iter().zip(&mat_specs[..4]).enumerate() {
        let (w, h, got) = read_tip(&four, asset);
        assert_eq!((w, h), (side, side));
        let expected = if side == 1024 { &comb_1024 } else { &comb_513 };
        assert_eq!(&got[1..side as usize], &expected[1..side as usize], "tip {idx} keeps 1-pixel lines");
    }

    let mixed_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![
            vec![SqlValue::Text("One".into()), SqlValue::Int(1)],
            vec![SqlValue::Text("Five".into()), SqlValue::Int(2)],
        ]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Blob(sut_pattern(&["t0"]))],
                vec![SqlValue::Int(2), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Blob(sut_pattern(&mat_names))],
            ],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", materials),
    ]);
    let mixed = read_sut(&mixed_db, "five.sut", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert!(mixed.notes.contains(&BrushImportNote::TipsScaledDown));
    let SavedBrushTip::Image { asset: single_asset, .. } = mixed.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
    let (sw, sh, single_px) = read_tip(&mixed, single_asset);
    assert_eq!((sw, sh), (1024, 1024));
    assert_eq!(&single_px[1..1024], &comb_1024[1..1024]);
    let SavedBrushTip::Images { assets: five_assets, .. } = mixed.manifest.brushes[1].tip.as_ref().unwrap() else { panic!() };
    assert_eq!(five_assets.len(), 5);
    for asset in five_assets {
        let (w, h, _) = read_tip(&mixed, asset);
        assert_eq!((w, h), (512, 512));
    }
}

fn photoshop_round(name: &str) -> Descriptor {
    Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
}

fn read_photoshop(presets: &[Descriptor]) -> ReadBrushArchive {
    let abr = write_v6_folders(2, &[], &[], presets, &vec![vec![]; presets.len()], true).unwrap();
    read_abr(&abr, "one.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
}

#[test]
fn a_photoshop_brush_that_names_no_opacity_paints_at_full_opacity() {
    let brush = read_photoshop(&[photoshop_round("Plain")]).imported.pack.brushes[0].painted().unwrap();
    assert_eq!((brush.opacity, brush.flow), (1.0, 1.0));
}

#[test]
fn a_photoshop_build_up_stroke_stays_within_the_opacity_of_its_stamps() {
    let brush = read_photoshop(&[photoshop_round("Airbrush").with("Rpt ", Value::Boolean(true))]).imported.pack.brushes[0].painted().unwrap();
    assert_eq!(brush.rendering.accumulation, layer_core::BrushAccumulation::Uniform);
}

#[test]
fn a_photoshop_brush_that_draws_without_a_tail_starts_unsmoothed_unless_its_file_says_otherwise() {
    let mixer = |name, options: Descriptor| photoshop_round(name).with("toolOptions", Value::Descriptor(options.with("wet", unit_f(b"#Prc", 45.0)).with("mix", unit_f(b"#Prc", 60.0))));
    let smoothed = Descriptor::new("toolOptions").with("smoothing", Value::Boolean(true)).with("smoothingValue", unit_f(b"#Prc", 20.0));
    let read = read_photoshop(&[photoshop_round("Plain"), mixer("Mixer", Descriptor::new("toolOptions")), mixer("Smoothed mixer", smoothed)]);
    let painted = read.imported.pack.brushes.iter().map(|brush| brush.painted().unwrap());
    let listed = read.manifest.brushes.iter().map(|brush| brush.to_snapshot().unwrap());
    for (brush, expected) in painted.chain(listed).zip([(true, 0.1), (false, 0.0), (false, 0.2)].into_iter().cycle()) {
        assert_eq!((layer_engine::shows_stroke_tail(&brush), brush.stabilization.strength), expected);
    }
}

#[test]
fn photoshop_controls_reach_the_pen_input_they_name_and_come_back_from_an_export() {
    let preset = |control| photoshop_round("Controlled")
        .with("useTipDynamics", Value::Boolean(true))
        .with("angleDynamics", brvr(control, 0.0, 0.0))
        .with("roundnessDynamics", brvr(control, 0.0, 0.0))
        .with("useScatter", Value::Boolean(true))
        .with("scatterDynamics", brvr(control, 40.0, 0.0));
    let unsupported = [BrushImportNote::AbrUnsupportedDynamics];
    for (control, follow, twist, notes) in [
        (3, 2.0, false, &[][..]),
        (4, 0.0, false, &unsupported[..]),
        (5, 4.0, false, &unsupported),
        (6, 1.0, false, &unsupported),
        (7, 0.0, false, &unsupported),
        (8, 3.0, true, &[]),
    ] {
        let read = read_photoshop(&[preset(control)]);
        let brush = &read.manifest.brushes[0];
        assert_eq!(brush.settings["angle_follow"], follow, "control {control}");
        assert_eq!(brush.settings.contains_key("roundness@twist"), twist, "control {control}");
        assert_eq!(brush.settings.contains_key("scatter_across@twist"), twist, "control {control}");
        assert!(!brush.settings.contains_key("angle@twist"), "control {control}");
        assert_eq!(read.notes, notes, "control {control}");
        if follow != 0.0 {
            let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
            let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
            assert_eq!(again.manifest.brushes[0].settings.get("angle_follow"), Some(&follow), "control {control}");
            assert_eq!(again.manifest.brushes[0].settings.contains_key("roundness@twist"), twist, "control {control}");
        }
    }
}

#[test]
fn photoshop_fades_keep_the_length_of_each_control() {
    let fade = |steps| Value::Descriptor(Descriptor::new("brVr").with("bVTy", Value::Integer(1)).with("fStp", Value::Integer(steps)));
    let preset = |size, flow| photoshop_round("Fading")
        .with("useTipDynamics", Value::Boolean(true))
        .with("szVr", fade(size))
        .with("usePaintDynamics", Value::Boolean(true))
        .with("prVr", fade(flow));
    let read = read_photoshop(&[preset(20, 100), preset(100, 20), preset(60, 60), preset(0, 60)]);
    for (brush, (size, flow)) in read.manifest.brushes.iter().zip([(20.0, 100.0), (100.0, 20.0), (60.0, 60.0), (f32::INFINITY, 60.0f32)]) {
        let longest = brush.settings["fade_steps"];
        assert_eq!(longest, if size.is_finite() { size.max(flow) } else { flow });
        for (target, own) in [(layer_core::BrushTarget::Diameter, size), (layer_core::BrushTarget::Flow, flow)] {
            if own.is_infinite() {
                assert!(!brush.settings.contains_key("size@fade"));
                continue;
            }
            for stamp in 0..=100 {
                let left = fade_multiplier(brush, target, (stamp as f32 / longest).min(1.0));
                let photoshop = (1.0 - stamp as f32 / own).max(0.0);
                assert!((left - photoshop).abs() < 0.12, "{target:?} over {own} stamps leaves {left} at stamp {stamp}, not {photoshop}");
            }
        }
    }
    assert_eq!(curve_keys(&read.manifest.brushes[2]), ["fade"]);
}

#[test]
fn abr_export_round_trips_folders_tips_settings_loss_notes_and_independent_reader() {
    let tip_px = vec![220u8; 16 * 16];
    let tip_id = layer_core::tip_masks::tip_identity(16, 16, &tip_px);
    let tip_png = layer_core::tip_masks::encode_tip_png(16, 16, &tip_px).unwrap();
    let set_uid = PortableId::random();
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.sets.push(PackSet { uid: set_uid, tool: layer_ui::Tool::Brush, name: "Sketching".into(), origin: None });
    let mut s1 = stamp_brush_base();
    s1.insert("size".into(), 64.0);
    s1.insert("roundness".into(), 0.5);
    s1.insert("spacing".into(), 0.22);
    s1.insert("angle".into(), -0.5);
    s1.insert("opacity".into(), 0.8);
    s1.insert("flow".into(), 0.65);
    s1.insert("size@pressure".into(), 0.7);
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name: "Graphite Stamp".into(), set: Some(PortableSetRef::Own(set_uid)), settings: s1,
        colors: BTreeMap::new(), curves: layer_ui::CurveOverrides::from([(PenInput::Pressure.into(), layer_ui::CurveChoice::Points(vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]))]),
        tip: Some(SavedBrushTip::image(layer_core::tip_masks::tip_asset_id(&tip_id))),
        second_tip: None,
        texture: None, brush_type: None, options: None, meta: None,
    });
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Pencil),
        name: "Dry Pencil".into(), set: Some(PortableSetRef::Own(set_uid)), settings: BTreeMap::new(),
        colors: BTreeMap::new(), curves: BTreeMap::new(), tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
    });

    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let mut tools = layer_ui::ToolMemory::default();
    let files = vec![layer_ui::brush_pack::ImportPackFilePlan { source_name: "Sketching".into(), pack: manifest.into_pack().unwrap(), notes: Vec::new() }];
    layer_ui::BrushLibraryOp::ImportPack { files, skipped: Vec::new(), library: Default::default() }.apply(&mut tools, &mut Default::default(), &loc).unwrap();
    let set = layer_ui::SetKey::Own(tools.own_set_uids().next().unwrap().0);
    let pack = tools.capture_abr_pack(&layer_ui::BrushExportTarget::Set { set }, &loc).unwrap();
    let loss = abr_export_loss_notes(&pack, &loc);
    assert!(loss.iter().any(|n| n.contains("pen curves")));
    assert!(loss.iter().any(|n| n.contains("Dry media")));

    let abr_bytes = export_abr(&pack, |kind, id| match (kind, id) {
        (BrushAssetKind::Tip, i) if i == tip_id => Ok(tip_png.clone()),
        _ => Err(BrushImportRefusal::MissingAsset),
    }).unwrap();
    let (ver, samp_n, desc_n, has_phry) = independent_v6_check(&abr_bytes).expect("independent v6 reader");
    assert_eq!((ver, samp_n, desc_n, has_phry), (6, 1, 1, true));

    let re = read_abr(&abr_bytes, "exported.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(re.manifest.brushes.len(), 2);
    assert_eq!(re.manifest.sets.len(), 1);
    assert_eq!(re.manifest.sets[0].name, "Sketching");
    let b0 = &re.manifest.brushes[0];
    assert_eq!(b0.name, "Graphite Stamp");
    assert!((b0.settings["size"] - 64.0).abs() < 0.01);
    assert!((b0.settings["spacing"] - 0.22).abs() < 0.01);
    assert!((b0.settings["angle"] - (-0.5)).abs() < 0.01);
    assert!((b0.settings["size@pressure"] - 0.7).abs() < 0.01);
}

#[test]
fn photoshop_scatter_reaches_half_a_tip_width_per_hundred_percent_up_to_its_thousand() {
    let presets = [8.0, 114.0, 368.0, 1000.0].map(|percent| photoshop_round("Scattered")
        .with("useScatter", Value::Boolean(true))
        .with("bothAxes", Value::Boolean(true))
        .with("scatterDynamics", brvr(0, percent, 0.0)));
    let read = read_photoshop(&presets);
    let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for manifest in [&read.manifest, &again.manifest] {
        for (brush, reach) in manifest.brushes.iter().zip([0.04, 0.57, 1.84, 5.0]) {
            for axis in ["scatter_across", "scatter_along"] {
                assert!((brush.settings[axis] - reach).abs() < 1e-4, "{axis}: {} for {reach}", brush.settings[axis]);
            }
        }
    }
}

#[test]
fn photoshop_jitter_only_shrinks_the_tip_and_turns_it_half_way_round_at_most() {
    let jittered = |size, angle, least| photoshop_round("Jittered")
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumDiameter", unit_f(b"#Prc", least))
        .with("szVr", brvr(0, size, least))
        .with("angleDynamics", brvr(0, angle, 0.0));
    let read = read_photoshop(&[jittered(40.0, 25.0, 10.0), jittered(90.0, 100.0, 30.0)]);
    let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for manifest in [&read.manifest, &again.manifest] {
        for (brush, (least, turn)) in manifest.brushes.iter().zip([(0.6, 0.125), (0.3, 0.5)]) {
            let brush = brush.to_snapshot().unwrap();
            let random = brush.mappings.iter().find(|m| m.target == layer_core::BrushTarget::Diameter && m.sensor == layer_core::BrushSensor::Random).unwrap();
            let size = [0.0, 1.0].map(|at| random.output_bias + random.output_scale * random.curve.sample(at));
            assert!((size[0] - least).abs() < 1e-5 && (size[1] - 1.0).abs() < 1e-5, "{size:?}");
            assert_eq!((brush.shape.size_jitter, brush.shape.rotation_jitter), (0.0, turn));
        }
    }
}

#[test]
fn photoshop_tilt_paints_in_full_upright_and_least_when_the_pen_lies_down() {
    let read = read_photoshop(&[photoshop_round("Leaning")
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumDiameter", unit_f(b"#Prc", 25.0))
        .with("szVr", brvr(3, 0.0, 25.0))
        .with("usePaintDynamics", Value::Boolean(true))
        .with("opVr", brvr(3, 0.0, 0.0))]);
    let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for manifest in [&read.manifest, &again.manifest] {
        let brush = manifest.brushes[0].to_snapshot().unwrap();
        for (target, least) in [(layer_core::BrushTarget::Diameter, 0.25), (layer_core::BrushTarget::Opacity, 0.0)] {
            let tilt = brush.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::TiltMagnitude).unwrap();
            for degrees in [0.0f32, 20.0, 45.0] {
                let lean = (degrees.to_radians() - tilt.input_min) / (tilt.input_max - tilt.input_min);
                let painted = tilt.output_bias + tilt.output_scale * tilt.curve.sample(lean);
                let expected = 1.0 - (1.0 - least) * degrees / 90.0;
                assert!((painted - expected).abs() < 1e-4, "{target:?} at {degrees} degrees: {painted} for {expected}");
            }
        }
    }
}

#[test]
fn photoshop_color_controls_start_from_the_first_color_at_their_full_value() {
    let shifting = |control| photoshop_round("Shifting").with("useColorDynamics", Value::Boolean(true)).with("clVr", Value::Descriptor(
        Descriptor::new("brVr").with("bVTy", Value::Integer(control)).with("fStp", Value::Integer(20)),
    ));
    let read = read_photoshop(&[shifting(1), shifting(2), shifting(3)]);
    let sensors = [layer_core::BrushSensor::FadeSteps, layer_core::BrushSensor::Pressure, layer_core::BrushSensor::TiltMagnitude];
    for ((brush, sensor), ends) in read.manifest.brushes.iter().zip(sensors).zip([[0.0, 1.0], [1.0, 0.0], [0.0, std::f32::consts::FRAC_2_PI]]) {
        let brush = brush.to_snapshot().unwrap();
        let shift = brush.mappings.iter().find(|m| m.target == layer_core::BrushTarget::SecondaryColor && m.sensor == sensor).unwrap();
        for (at, expected) in [0.0, 1.0].into_iter().zip(ends) {
            let mix = shift.output_bias + shift.output_scale * shift.curve.sample(at);
            assert!((mix - expected).abs() < 1e-4, "{sensor:?} at {at}: {mix} for {expected}");
        }
    }
}

#[test]
fn photoshop_pressure_and_fade_turn_the_tip_counterclockwise() {
    let turning = |control| photoshop_round("Turning").with("useTipDynamics", Value::Boolean(true)).with("angleDynamics", Value::Descriptor(
        Descriptor::new("brVr").with("bVTy", Value::Integer(control)).with("fStp", Value::Integer(20)),
    ));
    let read = read_photoshop(&[turning(2), turning(1)]);
    for (brush, sensor) in read.manifest.brushes.iter().zip([layer_core::BrushSensor::Pressure, layer_core::BrushSensor::FadeSteps]) {
        let brush = brush.to_snapshot().unwrap();
        let turn = brush.mappings.iter().find(|m| m.target == layer_core::BrushTarget::Rotation && m.sensor == sensor).unwrap();
        for quarter in [0.0, 0.25, 0.5, 1.0] {
            let angle = turn.output_bias + turn.output_scale * turn.curve.sample(quarter);
            let ahead = (angle + quarter * std::f32::consts::TAU) / std::f32::consts::TAU;
            assert!((ahead - ahead.round()).abs() < 1e-4, "{sensor:?} at {quarter}: {angle}");
        }
    }
}

#[test]
fn photoshop_pen_tilt_angle_lies_across_the_lean_and_keeps_upright_angle_and_jitter() {
    let preset = |angle_deg: f64, jitter_pct: f64| Descriptor::new("brushPreset")
        .with("Nm  ", txt("Tilted"))
        .with("Brsh", Value::Descriptor(
            Descriptor::new("computedBrush")
                .with("Dmtr", unit_f(b"#Pxl", 40.0))
                .with("Hrdn", unit_f(b"#Prc", 100.0))
                .with("Rndn", unit_f(b"#Prc", 25.0))
                .with("Angl", unit_f(b"#Ang", angle_deg))
                .with("Spcn", unit_f(b"#Prc", 25.0)),
        ))
        .with("useTipDynamics", Value::Boolean(true))
        .with("angleDynamics", brvr(3, jitter_pct, 0.0));
    let dab_angles = |brush: &layer_core::BrushSnapshot, tilt_deg: [f32; 2], points: usize| -> Vec<f32> {
        let tilt = tilt_deg.map(f32::to_radians);
        let mut generator = layer_engine::DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_stroke(layer_core::StrokeId(1), brush);
        let mut dabs = Vec::new();
        for i in 0..points {
            let pt = layer_core::StrokePoint {
                position: layer_core::Point { x: 40.0 + i as f32 * 25.0, y: 64.0 },
                pressure: 1.0,
                tilt,
                twist: 0.0,
                elapsed_micros: i as u32 * 10_000,
            };
            generator.append(pt, brush, &mut dabs);
        }
        dabs.into_iter().map(|d| d.rotation[1].atan2(d.rotation[0])).collect()
    };
    let angle_diff = |a: f32, b: f32| {
        let d = (a - b + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        d.abs()
    };

    for tip_deg in [0.0f64, 23.0, -37.0] {
        let read = read_photoshop(&[preset(tip_deg, 0.0)]);
        let raw_recipe = read.imported.pack.brushes[0].recipe.read("Tilted").unwrap();
        let written = layer_core::recipe::write(&raw_recipe);
        let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("pen-tilt recipe did not validate: {written}");
        };
        let brush = layer_core::recipe::compile(&reopened, &|_, _| None).unwrap().brush;
        assert_eq!(brush.shape.follow_tilt, 1.0);

        let upright = dab_angles(&brush, [0.0, 0.0], 2);
        let expected_upright = -(tip_deg as f32).to_radians();
        assert!(!upright.is_empty());
        assert!(angle_diff(upright[0], expected_upright) < 1e-4, "tip {tip_deg}: upright got {}", upright[0].to_degrees());

        for (tilt_deg, photocraft_ccw) in [
            ([45.0, 0.0], 90.0f32),
            ([0.0, 45.0], 0.0),
            ([-45.0, 0.0], -90.0),
            ([0.0, -45.0], 180.0),
            ([45.0, 45.0], 45.0),
            ([-45.0, 45.0], -45.0),
        ] {
            let angles = dab_angles(&brush, tilt_deg, 2);
            let expected_cw = -((tip_deg as f32 + photocraft_ccw).to_radians());
            assert!(
                angle_diff(angles[0], expected_cw) < 1e-4,
                "tip {tip_deg}, tilt {tilt_deg:?}: got {}°, expected {}°",
                angles[0].to_degrees(),
                expected_cw.to_degrees(),
            );
        }

        let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let again_brush = again.imported.pack.brushes[0].painted().unwrap();
        assert!(angle_diff(dab_angles(&again_brush, [45.0, 0.0], 2)[0], -((tip_deg as f32 + 90.0).to_radians())) < 1e-4);
    }

    let read_jit = read_photoshop(&[preset(23.0, 50.0)]);
    let jit_brush = read_jit.imported.pack.brushes[0].painted().unwrap();
    assert!((jit_brush.shape.rotation_jitter - 0.25).abs() < 1e-6);
    let center = -(23.0f32 + 90.0).to_radians();
    let leaned = dab_angles(&jit_brush, [45.0, 0.0], 30);
    assert!(leaned.iter().any(|&a| angle_diff(a, center) > 0.1));
    assert!(leaned.iter().all(|&a| angle_diff(a, center) <= std::f32::consts::FRAC_PI_2 + 1e-4));
}

#[test]
fn photoshop_brush_pose_holds_overridden_inputs_as_fixed_values_without_rules() {
    let angle_diff = |a: f32, b: f32| {
        let d = (a - b + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        d.abs()
    };

    let wash = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Watercolor Wash"))
        .with("Brsh", Value::Descriptor(
            Descriptor::new("computedBrush")
                .with("Dmtr", unit_f(b"#Pxl", 100.0))
                .with("Hrdn", unit_f(b"#Prc", 50.0))
                .with("Rndn", unit_f(b"#Prc", 80.0))
                .with("Angl", unit_f(b"#Ang", 15.0)),
        ))
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumDiameter", unit_f(b"#Prc", 20.0))
        .with("szVr", brvr(2, 0.0, 20.0))
        .with("minimumRoundness", unit_f(b"#Prc", 50.0))
        .with("roundnessDynamics", brvr(2, 0.0, 50.0))
        .with("angleDynamics", brvr(2, 0.0, 0.0))
        .with("usePaintDynamics", Value::Boolean(true))
        .with("opVr", brvr(2, 0.0, 10.0))
        .with("prVr", brvr(2, 0.0, 0.0))
        .with("useScatter", Value::Boolean(true))
        .with("scatterDynamics", brvr(2, 100.0, 0.0))
        .with("Cnt ", Value::Double(10.0))
        .with("countDynamics", brvr(2, 0.0, 0.0))
        .with("useColorDynamics", Value::Boolean(true))
        .with("colorDynamicsPerTip", Value::Boolean(true))
        .with("clVr", brvr(2, 0.0, 0.0))
        .with("toolOptions", Value::Descriptor(Descriptor::new("PbTl").with("Opct", unit_f(b"#Prc", 80.0)).with("flow", unit_f(b"#Prc", 100.0))))
        .with("useBrushPose", Value::Boolean(true))
        .with("overridePosePressure", Value::Boolean(true))
        .with("brushPosePressure", unit_f(b"#Prc", 9.0));

    let read = read_photoshop(&[wash]);
    assert!(read.notes.is_empty(), "{:?}", read.notes);
    let raw_recipe = read.imported.pack.brushes[0].recipe.read("Watercolor Wash").unwrap();
    let written = layer_core::recipe::write(&raw_recipe);
    let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
        panic!("pose recipe did not validate: {written}");
    };
    assert!(reopened.main.rules.is_empty(), "held pressure must emit no rules: {:?}", reopened.main.rules);
    let brush = layer_core::recipe::compile(&reopened, &|_, _| None).unwrap().brush;
    assert!(!brush.mappings.iter().any(|m| m.sensor == layer_core::BrushSensor::Pressure));
    assert!((brush.diameter - 100.0 * (0.2 + 0.8 * 0.09)).abs() < 1e-3, "diameter {}", brush.diameter);
    assert!((brush.flow - 0.09).abs() < 1e-4, "flow {}", brush.flow);
    assert!((brush.opacity - 0.8 * (0.1 + 0.9 * 0.09)).abs() < 1e-4, "opacity {}", brush.opacity);
    let expected_roundness = 0.8 * (0.5 + 0.5 * 0.09);
    assert!((1.0 / brush.aspect - expected_roundness).abs() < 1e-3, "roundness {}", 1.0 / brush.aspect);
    assert!((brush.path.jitter_across - 0.5 * 0.09).abs() < 1e-4, "scatter {}", brush.path.jitter_across);
    assert_eq!(brush.shape.count, 1);
    let expected_angle = -(15.0f32 + 360.0 * 0.09).to_radians();
    assert!(angle_diff(brush.angle_radians, expected_angle) < 1e-4, "angle {}", brush.angle_radians.to_degrees());
    let Some(&layer_core::recipe::table::Value::Number(mix)) = reopened.main.settings.get("second_color_mix") else {
        panic!("missing second_color_mix: {:?}", reopened.main.settings);
    };
    assert!((mix - 0.91).abs() < 1e-4, "second_color_mix {mix}");
    assert!(!brush.color_dynamics.classic_second_color_mix);

    let barrel = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Held Angle"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 50.0)).with("Angl", unit_f(b"#Ang", 10.0))))
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumDiameter", unit_f(b"#Prc", 0.0))
        .with("szVr", brvr(8, 0.0, 0.0))
        .with("angleDynamics", brvr(8, 0.0, 0.0))
        .with("useBrushPose", Value::Boolean(true))
        .with("overridePoseAngle", Value::Boolean(true))
        .with("brushPoseAngle", unit_f(b"#Ang", 90.0));
    let read_barrel = read_photoshop(&[barrel]);
    assert!(read_barrel.notes.is_empty(), "{:?}", read_barrel.notes);
    let barrel_recipe = read_barrel.imported.pack.brushes[0].recipe.read("Held Angle").unwrap();
    assert!(barrel_recipe.main.rules.is_empty(), "{:?}", barrel_recipe.main.rules);
    let barrel_brush = read_barrel.imported.pack.brushes[0].painted().unwrap();
    assert_eq!(barrel_brush.shape.follow_twist, 0.0);
    assert!((barrel_brush.diameter - 50.0 * 0.25).abs() < 1e-3, "diameter {}", barrel_brush.diameter);
    assert!(angle_diff(barrel_brush.angle_radians, -(10.0f32 + 90.0).to_radians()) < 1e-4);

    let tilted = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Held Tilt"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 60.0)).with("Angl", unit_f(b"#Ang", 20.0))))
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumDiameter", unit_f(b"#Prc", 20.0))
        .with("szVr", brvr(3, 0.0, 20.0))
        .with("angleDynamics", brvr(3, 0.0, 0.0))
        .with("useBrushPose", Value::Boolean(true))
        .with("overridePoseTiltX", Value::Boolean(true))
        .with("overridePoseTiltY", Value::Boolean(true))
        .with("brushPoseTiltX", unit_f(b"#Prc", 50.0))
        .with("brushPoseTiltY", unit_f(b"#Prc", 0.0));
    let read_tilt = read_photoshop(&[tilted]);
    assert!(read_tilt.notes.is_empty(), "{:?}", read_tilt.notes);
    let tilt_recipe = read_tilt.imported.pack.brushes[0].recipe.read("Held Tilt").unwrap();
    assert!(tilt_recipe.main.rules.is_empty(), "{:?}", tilt_recipe.main.rules);
    let tilt_brush = read_tilt.imported.pack.brushes[0].painted().unwrap();
    assert_eq!(tilt_brush.shape.follow_tilt, 0.0);
    assert!((tilt_brush.diameter - 60.0 * (0.2 + 0.8 * 0.5)).abs() < 1e-3, "diameter {}", tilt_brush.diameter);
    assert!(angle_diff(tilt_brush.angle_radians, -(20.0f32 + 90.0).to_radians()) < 1e-4);

    let half_tilt = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Half Tilt"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 60.0))))
        .with("useTipDynamics", Value::Boolean(true))
        .with("angleDynamics", brvr(3, 0.0, 0.0))
        .with("useBrushPose", Value::Boolean(true))
        .with("overridePoseTiltX", Value::Boolean(true))
        .with("brushPoseTiltX", unit_f(b"#Prc", 50.0));
    let read_half = read_photoshop(&[half_tilt]);
    assert!(read_half.notes.contains(&BrushImportNote::AbrUnsupportedDynamics));

    let pose_no_override = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Not Held"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 40.0))))
        .with("usePaintDynamics", Value::Boolean(true))
        .with("prVr", brvr(2, 0.0, 0.0))
        .with("useBrushPose", Value::Boolean(true))
        .with("overridePosePressure", Value::Boolean(false))
        .with("brushPosePressure", unit_f(b"#Prc", 9.0));
    let read_open = read_photoshop(&[pose_no_override]);
    let open_brush = read_open.imported.pack.brushes[0].painted().unwrap();
    assert!((open_brush.flow - 1.0).abs() < 1e-4);
    assert!(open_brush.mappings.iter().any(|m| m.sensor == layer_core::BrushSensor::Pressure && m.target == layer_core::BrushTarget::Flow));
}

#[test]
fn photoshop_round_hardness_matches_gaussian_profile_and_round_trips() {
    const PHOTOSHOP_PROFILE: [(f32, f32, f32); 5] = [
        (0.00, 0.00, 0.664),
        (0.25, 0.34, 0.470),
        (0.50, 0.63, 0.290),
        (0.75, 0.81, 0.170),
        (1.00, 1.00, 0.000),
    ];
    let rmse = |core: f32, shoulder: f32, capy_h: f32| {
        let radius = 50.0f32;
        let edge_px = 1.2f32;
        let pc_core = (core * radius).min(radius - edge_px).max(0.0);
        let pc_shoulder = (shoulder * radius).max(edge_px);
        let edge = (1.0 - capy_h).max(1.0 / radius);
        let samples = 180usize;
        let sum_sq: f32 = (0..=samples).map(|i| {
            let d = (i as f32 / samples as f32) * 1.8 * radius;
            let pc = if d <= pc_core { 1.0 } else { (-((d - pc_core) / pc_shoulder).powi(2)).exp() };
            let fall = (1.0 - (1.0 - d / radius) / edge).clamp(0.0, 1.0);
            let capy = ((-3.2461 * fall * fall).exp2() - 0.1053992) / 0.8946008;
            (pc - capy).powi(2)
        }).sum();
        (sum_sq / (samples + 1) as f32).sqrt()
    };

    let presets: Vec<Descriptor> = PHOTOSHOP_PROFILE.iter().map(|&(h, _, _)| {
        Descriptor::new("brushPreset")
            .with("Nm  ", txt(&format!("Round {}", (h * 100.0) as u32)))
            .with("Brsh", Value::Descriptor(
                Descriptor::new("computedBrush")
                    .with("Dmtr", unit_f(b"#Pxl", 100.0))
                    .with("Hrdn", unit_f(b"#Prc", f64::from(h * 100.0))),
            ))
    }).collect();
    let read = read_photoshop(&presets);
    let exported = export_abr(&read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_abr(&exported, "again.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();

    for (i, &(h, core, shoulder)) in PHOTOSHOP_PROFILE.iter().enumerate() {
        let imported_h = read.imported.pack.brushes[i].painted().unwrap().hardness;
        let round_tripped_h = again.imported.pack.brushes[i].painted().unwrap().hardness;
        assert!((imported_h - round_tripped_h).abs() < 1e-4, "h={h}: {imported_h} vs {round_tripped_h}");
        if h < 1.0 {
            let error = rmse(core, shoulder, imported_h);
            assert!(error < 0.07, "h={h}: {error} away from Photoshop's fade");
        } else {
            assert!((imported_h - 1.0).abs() < 1e-5);
        }
    }

    let legacy = write_v12(2, &[
        LegacyBrush { name: "Soft".into(), spacing: 25, anti_alias: true, tip: LegacyTip::Computed { diameter: 100, hardness: 0, angle: 0, roundness: 100 } },
        LegacyBrush { name: "Mid".into(), spacing: 25, anti_alias: true, tip: LegacyTip::Computed { diameter: 100, hardness: 50, angle: 0, roundness: 100 } },
    ], true).unwrap();
    let leg = read_abr(&legacy, "legacy.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((leg.imported.pack.brushes[0].painted().unwrap().hardness - read.imported.pack.brushes[0].painted().unwrap().hardness).abs() < 1e-5);
    assert!((leg.imported.pack.brushes[1].painted().unwrap().hardness - read.imported.pack.brushes[2].painted().unwrap().hardness).abs() < 1e-5);
}

#[test]
fn photoshop_roundness_flattens_the_tip_inside_its_own_size() {
    let shaped = |control, jitter, least| photoshop_round("Flat")
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumRoundness", unit_f(b"#Prc", least))
        .with("roundnessDynamics", brvr(control, jitter, least));
    let read = read_photoshop(&[shaped(2, 0.0, 25.0), shaped(0, 40.0, 25.0), shaped(0, 100.0, 60.0)]);
    let roundness = |index: usize, sensor| {
        let brush = read.imported.pack.brushes[index].painted().unwrap();
        let mapping = brush.mappings.iter().find(|m| m.target == layer_core::BrushTarget::Aspect && m.sensor == sensor).unwrap();
        [0.0, 0.2, 1.0].map(|at| 1.0 / (brush.aspect * (mapping.output_bias + mapping.output_scale * mapping.sample(at))))
    };
    for (index, sensor, expected) in [
        (0, layer_core::BrushSensor::Pressure, [0.25, 0.4, 1.0]),
        (1, layer_core::BrushSensor::Random, [0.7, 0.76, 1.0]),
        (2, layer_core::BrushSensor::Random, [0.6, 0.68, 1.0]),
    ] {
        for (found, expected) in roundness(index, sensor).into_iter().zip(expected) {
            assert!((found - expected).abs() < 1e-3, "{index}: {found} for {expected}");
        }
    }
}

#[test]
fn a_clip_studio_tip_squashed_sideways_keeps_its_size_as_the_long_side() {
    let picture = [[200u8, 0], [90, 0]].concat();
    let material = make_tar(&[("thumbnail/thumbnail.png", &layer_core::tip_masks::encode_tip_png(2, 2, &picture).unwrap())]);
    let path = utf16le("0:data:tip");
    let slot = [&((8 + path.len()) as i32).to_be_bytes()[..], &(path.len() as i32).to_be_bytes(), &path].concat();
    let keys = [&8i32.to_be_bytes()[..], &1i32.to_be_bytes(), &slot].concat();
    let read = |vertical, thickness| {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Flat".into()), SqlValue::Int(1)]]),
            (
                "Variant",
                "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushThickness REAL, BrushVerticalThicknes INTEGER, BrushRotation REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
                vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(thickness), SqlValue::Int(vertical), SqlValue::Real(30.0), SqlValue::Int(1), SqlValue::Blob(keys.clone())]],
            ),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:tip".into()), SqlValue::Blob(material.clone())]]),
        ]);
        let read = read_sut(&db, "flat.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let brush = read.manifest.brushes[0].to_snapshot().unwrap();
        let SavedBrushTip::Image { asset, .. } = read.manifest.brushes[0].tip.as_ref().unwrap() else { panic!() };
        let (_, _, pixels) = decode_tip_png(&read.assets[&(BrushAssetKind::Tip, tip_id_from_asset(asset).unwrap().into())]).unwrap();
        (brush.diameter, 1.0 / brush.aspect, read.manifest.brushes[0].settings["angle"].to_degrees().round(), pixels)
    };
    let [upright, sideways] = [read(1, 25.0), read(0, 25.0)];
    assert_eq!((upright.0, upright.1, upright.2), (40.0, 0.25, 30.0));
    assert_eq!((sideways.0, sideways.1, sideways.2), (40.0, 0.25, -60.0));
    let clockwise = |p: &[u8]| vec![p[2], p[0], p[3], p[1]];
    assert_eq!(sideways.3, clockwise(&upright.3));
    assert_eq!(read(0, 100.0).3, upright.3);
}

#[test]
fn abr_scatter_driven_by_pressure_keeps_its_full_pressure_reach_through_a_round_trip() {
    let set_uid = PortableId::random();
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.sets.push(PackSet { uid: set_uid, tool: layer_ui::Tool::Brush, name: "Spray".into(), origin: None });
    for (name, axis, fixed, pressure) in [("Pressed", "scatter_across", 0.0, 1.0), ("Ranged", "scatter_across", 1.0, 0.25), ("Along", "scatter_along", 0.0, 1.0)] {
        let mut settings = stamp_brush_base();
        settings.insert(axis.into(), fixed);
        settings.insert(format!("{axis}@pressure"), pressure);
        manifest.brushes.push(PackBrush {
            uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
            name: name.into(), set: Some(PortableSetRef::Own(set_uid)), settings,
            colors: BTreeMap::new(), curves: BTreeMap::new(), tip: None, second_tip: None, texture: None, brush_type: None, options: None, meta: None,
        });
    }
    let abr_bytes = export_abr(&manifest.into_pack().unwrap(), |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let re = read_abr(&abr_bytes, "spray.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let reach_on = |name: &str, axis: &str| {
        let settings = &re.manifest.brushes.iter().find(|b| b.name == name).unwrap().settings;
        let fixed = settings.get(axis).copied().unwrap_or(0.0);
        let dynamic = settings.get(&format!("{axis}@pressure")).copied().unwrap_or(0.0);
        (fixed, fixed + dynamic * layer_core::SCATTER_DYNAMIC_DIAMETERS)
    };
    let reach = |name: &str| reach_on(name, "scatter_across");
    let (along_fixed, along_peak) = reach_on("Along", "scatter_along");
    assert!(along_fixed.abs() < 0.01 && (along_peak - 2.0).abs() < 0.01, "pressure on Along alone must survive export, got {along_fixed}..{along_peak}");
    let (pressed_fixed, pressed_peak) = reach("Pressed");
    assert!(pressed_fixed.abs() < 0.01 && (pressed_peak - 2.0).abs() < 0.01, "pressure alone must scatter up to two diameters, got {pressed_fixed}..{pressed_peak}");
    let (_, ranged_peak) = reach("Ranged");
    assert!((ranged_peak - 1.5).abs() < 0.01, "a fixed and a pressure scatter must keep their 1.5 diameter peak, got {ranged_peak}");
}

fn utf16le(s: &str) -> Vec<u8> { s.encode_utf16().flat_map(u16::to_le_bytes).collect() }

fn make_tar(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, data) in files {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[124..135].copy_from_slice(format!("{:011o}", data.len()).as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        out.extend_from_slice(&h);
        out.extend_from_slice(data);
        out.resize(out.len().div_ceil(512) * 512, 0);
    }
    out.extend_from_slice(&[0; 1024]);
    out
}

fn make_effector(on: u32, least: [u32; 4], pressure: &[(f64, f64)]) -> Vec<u8> {
    let mut c = Vec::new();
    if !pressure.is_empty() {
        for v in [12u32, pressure.len() as u32, 16] { c.extend(v.to_be_bytes()); }
        for &(x, y) in pressure { c.extend(x.to_be_bytes()); c.extend(y.to_be_bytes()); }
    }
    let mut out = Vec::new();
    for v in [44u32, 0x1f0, on, least[0], least[1], least[2], least[3], 0, c.len() as u32, 0, 100] {
        out.extend(v.to_be_bytes());
    }
    out.extend(c);
    out
}

fn make_taper_targets(entries: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    for v in [12u32, entries.len() as u32, 12] { out.extend(v.to_be_bytes()); }
    for &(id, on, amt) in entries { for v in [id, on, amt] { out.extend(v.to_be_bytes()); } }
    out
}

#[test]
fn sutg_reads_folders_mm_ppi_curves_taper_spray_texture_missing_material_non_brush_and_256_cap() {
    let tip_png = layer_core::tip_masks::encode_tip_png(16, 16, &vec![40u8; 256]).unwrap();
    let tex_png = layer_core::tip_masks::encode_tip_png(16, 16, &vec![90u8; 256]).unwrap();
    let mut fake_layer = b"\x89C2F\r\n\x1a\n".to_vec();
    fake_layer.extend_from_slice(&layer_core::tip_masks::encode_tip_png(64, 64, &vec![0u8; 4096]).unwrap());
    let tip_tar = make_tar(&[("thumbnail/thumbnail.png", &tip_png), ("data/material_0.layer", &fake_layer)]);

    let mut pat_blob = vec![0u8; 6];
    pat_blob.extend(utf16le("0:data:tip-1"));
    pat_blob.extend([0, 0]);
    let mut pat_missing = vec![0u8; 6];
    pat_missing.extend(utf16le("0:data:gone"));
    let mut tex_blob = vec![0u8; 6];
    tex_blob.extend(utf16le("0:data:tex-1"));

    let u_root = vec![1, 1, 1, 1];
    let u_folder = vec![2, 2, 2, 2];
    let u_b1 = vec![3, 3, 3, 3];
    let u_b2 = vec![4, 4, 4, 4];
    let u_fill = vec![5, 5, 5, 5];
    let u_b3 = vec![6, 6, 6, 6];

    let db = test_database(&[
        ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlValue::Blob(u_root.clone())]]),
        (
            "Node",
            "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)",
            vec![
                vec![SqlValue::Blob(u_root), SqlValue::Text("Root".into()), SqlValue::Int(0), SqlValue::Blob(u_folder.clone()), SqlValue::Blob(vec![0])],
                vec![SqlValue::Blob(u_folder), SqlValue::Text("Inks".into()), SqlValue::Int(0), SqlValue::Blob(u_b1.clone()), SqlValue::Blob(u_b3.clone())],
                vec![SqlValue::Blob(u_b1), SqlValue::Text("G-Pen".into()), SqlValue::Int(10), SqlValue::Blob(vec![0]), SqlValue::Blob(u_b2.clone())],
                vec![SqlValue::Blob(u_b2), SqlValue::Text("Spray".into()), SqlValue::Int(11), SqlValue::Blob(vec![0]), SqlValue::Blob(u_fill.clone())],
                vec![SqlValue::Blob(u_fill), SqlValue::Text("Bucket".into()), SqlValue::Int(12), SqlValue::Blob(vec![0]), SqlValue::Blob(vec![0])],
                vec![SqlValue::Blob(u_b3), SqlValue::Text("MissingTip".into()), SqlValue::Int(13), SqlValue::Blob(vec![0]), SqlValue::Blob(vec![0])],
            ],
        ),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushHardness REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushThickness REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushSizeEffector BLOB, BrushUseIn INTEGER, BrushInLength REAL, BrushInLengthUnit INTEGER, BrushInOutType INTEGER, BrushInOutTarget BLOB, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushSpraySizeUnit INTEGER, BrushSprayDensity INTEGER, BrushSprayBias INTEGER, TextureImage BLOB, TextureDensity REAL, TextureCompositeMode INTEGER, TextureForPlot INTEGER, BrushIntervalEffector BLOB)",
            vec![
                vec![
                    SqlValue::Int(10), SqlValue::Real(2.0), SqlValue::Int(2), SqlValue::Real(80.0), SqlValue::Real(15.0), SqlValue::Int(0), SqlValue::Real(140.0),
                    SqlValue::Int(1), SqlValue::Blob(pat_blob), SqlValue::Blob(make_effector(0x10, [20, 100, 0, 0], &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)])),
                    SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Blob(make_taper_targets(&[(1001, 1, 75)])),
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Blob(tex_blob), SqlValue::Real(50.0), SqlValue::Int(4), SqlValue::Int(1),
                    SqlValue::Blob(make_effector(0x80, [0, 0, 0, 60], &[])),
                ],
                vec![
                    SqlValue::Int(11), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Real(90.0), SqlValue::Real(20.0), SqlValue::Int(0), SqlValue::Real(100.0),
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null,
                    SqlValue::Int(1), SqlValue::Real(10.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Blob(make_taper_targets(&[(1001, 0, 100)])),
                    SqlValue::Int(1), SqlValue::Real(8.0), SqlValue::Int(0), SqlValue::Int(12), SqlValue::Int(50),
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Blob(make_effector(0x80, [0, 0, 0, 60], &[])),
                ],
                vec![
                    SqlValue::Int(12), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                ],
                vec![
                    SqlValue::Int(13), SqlValue::Real(20.0), SqlValue::Int(0), SqlValue::Real(50.0), SqlValue::Real(10.0), SqlValue::Int(0), SqlValue::Real(100.0),
                    SqlValue::Int(1), SqlValue::Blob(pat_missing), SqlValue::Null,
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                ],
            ],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![
                vec![SqlValue::Text("0:data:tip-1".into()), SqlValue::Blob(tip_tar)],
                vec![SqlValue::Text("0:data:tex-1".into()), SqlValue::Blob(tex_png)],
            ],
        ),
    ]);

    assert_eq!(classify_prefix(&db, "renamed.bin"), PrefixClass::BrushArchive);
    let unrelated = test_database(&[("Notes", "CREATE TABLE Notes(id INTEGER, body TEXT)", vec![vec![SqlValue::Int(1), SqlValue::Text("hi".into())]])]);
    assert_eq!(classify_prefix(&unrelated, "notes.sqlite"), PrefixClass::Other);

    let cancel = AtomicBool::new(false);
    let at_default = read_sut(&db, "pack.sutg", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(at_default.manifest.sets.len(), 1);
    assert_eq!(at_default.manifest.sets[0].name, "Inks");
    assert_eq!(at_default.manifest.brushes.len(), 3);
    let gpen = &at_default.manifest.brushes[0];
    assert_eq!(gpen.set, Some(PortableSetRef::Own(at_default.manifest.sets[0].uid)));
    assert!((gpen.settings["size"] - (2.0 * 350.0 / 25.4) as f32).abs() < 0.05);
    assert!((gpen.settings["roundness"] - (100.0 / 140.0)).abs() < 1e-4);
    assert_eq!(gpen.settings.get("taper"), Some(&(TaperMode::Fixed as u8 as f32)));
    assert_eq!(gpen.settings.get("grain_mode"), Some(&(GrainBlendMode::Height as u8 as f32)));
    assert_eq!(gpen.settings.get("grain_depth"), Some(&0.125));
    assert_eq!(gpen.settings.get("grain_placement"), Some(&(GrainPlacement::CanvasFixed as u8 as f32)));
    assert!(gpen.curves.contains_key(&PenInput::Pressure.into()));
    assert!(matches!(gpen.tip, Some(SavedBrushTip::Image { .. })));
    assert!((gpen.settings["spacing@random"] - 0.4).abs() < 1e-6);
    assert_eq!(gpen.settings.get("grain_brightness"), Some(&0.0));
    assert_eq!(gpen.settings.get("grain_contrast"), Some(&0.0));

    let spray = &at_default.manifest.brushes[1];
    assert_eq!(spray.settings.get("size"), Some(&8.0));
    assert_eq!(spray.settings.get("count"), Some(&12.0));
    assert_eq!(spray.settings.get("scatter_bias"), Some(&0.5));
    assert_eq!(spray.settings.get("taper"), Some(&(TaperMode::Off as u8 as f32)), "a start that changes nothing turns taper off");
    assert!(!spray.settings.contains_key("spacing@random"));
    assert_eq!(spray.tip, Some(SavedBrushTip::Round));

    let missing = &at_default.manifest.brushes[2];
    assert_eq!(missing.set, None);
    assert_eq!(missing.tip, Some(SavedBrushTip::Round));

    assert!(at_default.notes.contains(&BrushImportNote::SutSkippedNonBrushes { count: 1 }));
    assert!(at_default.notes.contains(&BrushImportNote::SutPhysicalSizeDefaultPpi));
    assert!(at_default.notes.contains(&BrushImportNote::SutPreviewTips));
    assert!(at_default.notes.contains(&BrushImportNote::SutMissingMaterials));

    let at_600 = read_sut(&db, "pack.sutg", Some(600.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert!((at_600.manifest.brushes[0].settings["size"] - (2.0 * 600.0 / 25.4) as f32).abs() < 0.05);
    assert!(!at_600.notes.contains(&BrushImportNote::SutPhysicalSizeDefaultPpi));

    let many_nodes: Vec<Vec<SqlValue>> = (1..=260).map(|i| vec![SqlValue::Text(format!("B{i}")), SqlValue::Int(i)]).collect();
    let many_vars: Vec<Vec<SqlValue>> = (1..=260).map(|i| vec![SqlValue::Int(i), SqlValue::Real(12.0)]).collect();
    let big_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", many_nodes),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", many_vars),
    ]);
    let big = read_sut(&big_db, "big.sutg", Some(300.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(big.manifest.brushes.len(), 260);
    let _ = BrushTipOrder::Repeat;
}

#[test]
fn sut_image_tip_nearly_as_large_as_the_file_keeps_its_image() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let noise: Vec<u8> = (0..512 * 512).map(|_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    }).collect();
    let tip_png = layer_core::tip_masks::encode_tip_png(512, 512, &noise).unwrap();
    let mut pattern = vec![0u8; 6];
    pattern.extend(utf16le("0:data:big-tip"));
    pattern.extend([0, 0]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Big".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(1), SqlValue::Blob(pattern)]],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![vec![SqlValue::Text("0:data:big-tip".into()), SqlValue::Blob(tip_png.clone())]],
        ),
    ]);
    assert!(2 * tip_png.len() > db.len(), "the tip and its cell payload must not fit the file size together");

    let read = read_sut(&db, "big.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(matches!(read.manifest.brushes[0].tip, Some(SavedBrushTip::Image { .. })), "{:?}", read.manifest.brushes[0].tip);
    assert!(!read.notes.contains(&BrushImportNote::SutMissingMaterials));
}

fn c2f_offscreen_layer(filler_tables: usize, attribute: Vec<u8>, tiles: &[Option<Vec<u8>>]) -> Vec<u8> {
    let names: Vec<_> = (0..filler_tables).map(|n| format!("Meta{n}")).collect();
    let mut tables: Vec<_> = names.iter().map(|name| (name.as_str(), "", (0..1200).map(|n| vec![SqlValue::Int(n)]).collect())).collect();
    tables.push((
        "Offscreen",
        "CREATE TABLE Offscreen(_PW_ID INTEGER PRIMARY KEY, Attribute BLOB, BlockData BLOB)",
        vec![vec![SqlValue::Int(1), SqlValue::Blob(attribute), SqlValue::Blob(layer_psd::clip::test_support::make_block_stream(tiles, true))]],
    ));
    let mut database = test_database(&tables);
    database[..5120].fill(0xA5);
    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let body = [&kind[..], data].concat();
        [&(data.len() as u32).to_le_bytes()[..], &body, &layer_core::package::archive::crc32(&body).to_le_bytes()].concat()
    };
    [
        &b"\x89C2F\r\n\x1a\n"[..],
        &chunk(b"HEAD", &[]),
        &chunk(b"dATA", &[&[1, 0][..], &[7; 8], &database[..5120]].concat()),
        &chunk(b"dATA", &[&[0, 0][..], &database[5120..]].concat()),
        &chunk(b"TAIL", &[]),
    ].concat()
}

fn clip_layer_with_extent(width: u32, height: u32) -> Vec<u8> {
    let tile = psd_format::compression::zip_compress(&vec![0u8; 2 * 256 * 256]);
    let attribute = layer_psd::clip::test_support::make_offscreen_attr(width, height, 1, 1, false, 1, 1, false);
    c2f_offscreen_layer(0, attribute, &[Some(tile)])
}

fn clip_material_layer(width: u32, height: u32, inked_rows: usize, filler_tables: usize) -> Vec<u8> {
    let (grid_w, grid_h) = (width.div_ceil(256), height.div_ceil(256));
    let mut tiles: Vec<_> = (0..grid_w as usize).map(|tile| {
        let mut planes = vec![0u8; 2 * 256 * 256];
        for y in 0..inked_rows {
            let inked = (width as usize - tile * 256).min(256);
            planes[y * 256..y * 256 + inked].fill(255);
        }
        Some(psd_format::compression::zip_compress(&planes))
    }).collect();
    tiles.resize((grid_w * grid_h) as usize, None);
    let attribute = layer_psd::clip::test_support::make_offscreen_attr(width, height, grid_w, grid_h, false, 1, 1, false);
    c2f_offscreen_layer(filler_tables, attribute, &tiles)
}

fn sut_with_material(layer: &[u8], texture: bool) -> Vec<u8> {
    sut_with_materials(&[("0:data:full-tip", layer)], texture)
}

fn sut_with_materials(layers: &[(&str, &[u8])], texture: bool) -> Vec<u8> {
    let preview = layer_core::tip_masks::encode_tip_png(16, 16, &[40; 256]).unwrap();
    let materials = layers.iter().map(|&(path, layer)| vec![SqlValue::Text(path.into()), SqlValue::Blob(make_tar(&[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", layer)]))]).collect();
    let mut pattern = vec![0u8; 6];
    pattern.extend(utf16le("0:data:full-tip"));
    pattern.extend([0, 0]);
    let variant = if texture {
        vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Null, SqlValue::Blob(pattern), SqlValue::Real(50.0)]
    } else {
        vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(1), SqlValue::Blob(pattern), SqlValue::Null, SqlValue::Null]
    };
    test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Full".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, TextureImage BLOB, TextureScale2 REAL)",
            vec![variant],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            materials,
        ),
    ])
}

fn imported_tip(sut: &[u8], budget: &mut BrushJobBudget) -> (u32, Vec<u8>, bool) {
    let read = read_sut(sut, "full.sut", None, budget, &AtomicBool::new(false)).unwrap();
    let Some(SavedBrushTip::Image { asset, .. }) = &read.manifest.brushes[0].tip else { panic!("{:?}", read.manifest.brushes[0].tip) };
    let pic = layer_core::tip_masks::decode_tip_picture_png(&read.assets[&(BrushAssetKind::Tip, tip_id_from_asset(asset).unwrap().into())]).unwrap();
    (pic.width, pic.alpha_mask(), read.notes.contains(&BrushImportNote::SutPreviewTips))
}

#[test]
fn clip_studio_tips_come_from_the_full_size_material_behind_the_preview() {
    let layer = clip_material_layer(300, 200, 100, 0);
    let sut = sut_with_material(&layer, false);
    let (side, mask, preview) = imported_tip(&sut, &mut BrushJobBudget::for_process());
    assert_eq!(side, 300, "the tip keeps the material's own size, not the preview's");
    let at = |x: usize, y: usize| mask[(50 + y) * 300 + x];
    assert_eq!((at(10, 10), at(290, 99), at(10, 100), at(290, 190)), (255, 255, 0, 0), "the inked top half fills the tip, centred in its square");
    assert!(!preview);

    let tight = sut.len() as u64 + 3 * layer.len() as u64 + (1 << 20) + 3 * 300 * 200 - 1;
    assert_eq!(imported_tip(&sut, &mut BrushJobBudget::for_process().with_max_bytes(tight)).0, 16, "a material too large for the job's memory keeps its preview");
    assert_eq!(imported_tip(&sut, &mut BrushJobBudget::for_process().with_max_bytes(tight + 1)).0, 300);
}

#[test]
fn clip_studio_materials_come_from_their_own_path() {
    let (longer, own) = (clip_material_layer(64, 64, 64, 0), clip_material_layer(128, 128, 128, 0));
    let layers: [(&str, &[u8]); 2] = [("0:data:full-tip-2", &longer), ("0:data:full-tip", &own)];
    assert_eq!(imported_tip(&sut_with_materials(&layers, false), &mut BrushJobBudget::for_process()).0, 128);
    let read = read_sut(&sut_with_materials(&layers, true), "paper.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let Some(SavedBrushTexture::Image { asset, .. }) = &read.manifest.brushes[0].texture else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &read.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [128, 128]);
}

#[test]
fn clip_studio_materials_are_found_behind_many_metadata_rows() {
    assert_eq!(imported_tip(&sut_with_material(&clip_material_layer(300, 200, 100, 8), false), &mut BrushJobBudget::for_process()).0, 300);
}

#[test]
fn clip_studio_materials_wider_than_a_texture_still_become_full_detail_tips() {
    let (side, mask, preview) = imported_tip(&sut_with_material(&clip_material_layer(4400, 8, 8, 0), false), &mut BrushJobBudget::for_process());
    assert_eq!(side, 512);
    assert!(!preview);
    assert!(mask[255 * 512 + 10] > 0 && mask[255 * 512 + 500] > 0, "the thin line spans the reduced colored tip");

    let (w, h) = (4400u32, 8u32);
    let (grid_w, grid_h) = (w.div_ceil(256), h.div_ceil(256));
    let mut ink_tiles: Vec<_> = (0..grid_w as usize).map(|tile| {
        let mut plane = vec![0u8; 256 * 256];
        let inked = (w as usize - tile * 256).min(256);
        for y in 0..h as usize {
            plane[y * 256..y * 256 + inked].fill(255);
        }
        Some(psd_format::compression::zip_compress(&plane))
    }).collect();
    ink_tiles.resize((grid_w * grid_h) as usize, None);
    let ink_attr = layer_psd::clip::test_support::make_offscreen_attr(w, h, grid_w, grid_h, false, 1, 0, false);
    let ink_layer = c2f_offscreen_layer(0, ink_attr, &ink_tiles);
    let (ink_side, ink_mask, ink_preview) = imported_tip(&sut_with_material(&ink_layer, false), &mut BrushJobBudget::for_process());
    assert_eq!(ink_side, 1024);
    assert!(!ink_preview);
    assert!(ink_mask[511 * 1024 + 10] > 0 && ink_mask[511 * 1024 + 1010] > 0, "the thin line spans the reduced ink tip");
}

#[test]
fn clip_studio_materials_with_a_damaged_chunk_keep_their_preview() {
    let mut layer = clip_material_layer(300, 200, 100, 0);
    let width_at = layer.windows(4).position(|w| w == 300u32.to_be_bytes()).unwrap();
    layer[width_at + 3] = 40;
    let (side, _, preview) = imported_tip(&sut_with_material(&layer, false), &mut BrushJobBudget::for_process());
    assert_eq!((side, preview), (16, true));
}

#[test]
fn clip_studio_oversized_layer_dimensions_fall_back_to_preview() {
    let layer = clip_layer_with_extent(2_000_000_433, 3_074_456_680);
    let (side, _, preview) = imported_tip(&sut_with_material(&layer, false), &mut BrushJobBudget::for_process());
    assert_eq!((side, preview), (16, true));
}

#[test]
fn clip_studio_zero_width_layer_fallback_keeps_texture_scale() {
    let layer = clip_layer_with_extent(0, 16);
    let read = read_sut(&sut_with_material(&layer, true), "zero-width.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 0.5).abs() < 1e-6);
}

#[test]
fn clip_studio_brushes_keep_correction_and_both_ends_off_when_they_turn_them_off() {
    let (off, on, missing) = (|| SqlValue::Int(0), || SqlValue::Int(1), || SqlValue::Null);
    let rising = || SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &[(0.0, 0.0), (1.0, 1.0)]));
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Off", "Unsaid", "Starts"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, FlickerReduction INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL, BrushSizeEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(40.0), off(), off(), off(), SqlValue::Real(30.0), rising()],
                vec![SqlValue::Int(2), SqlValue::Real(40.0), missing(), off(), missing(), SqlValue::Real(30.0), rising()],
                vec![SqlValue::Int(3), SqlValue::Real(40.0), missing(), on(), off(), SqlValue::Real(30.0), rising()],
            ],
        ),
    ]);
    let read = read_sut(&db, "switches.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let snapshot = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        brush.to_snapshot().unwrap()
    };
    let (off, unsaid, starts) = (snapshot("Off"), snapshot("Unsaid"), snapshot("Starts"));
    assert_eq!((off.stabilization.strength, off.taper_for_input(false).lengths()), (0.0, None));
    assert!(unsaid.stabilization.strength > 0.0);
    assert_eq!(unsaid.taper_for_input(false).lengths(), Some([BrushTaper::AUTO_WIDTHS; 2]));
    assert_eq!(starts.stabilization.strength, unsaid.stabilization.strength);
    assert_eq!((starts.taper.mode, starts.taper.fixed_widths[0]), (TaperMode::Fixed, 0.75));
}

#[test]
fn clip_studio_stabilization_and_post_correction_import_as_smoothing() {
    let rows = [
        ("Inker", Some(50), Some(0), Some(0), Some(10), Some(0), Some(0.5)),
        ("Chain", Some(30), Some(0), Some(1), Some(40), Some(0), Some(0.5)),
        ("Light", Some(6), Some(0), Some(0), Some(10), Some(0), Some(0.06)),
        ("Full", Some(100), Some(0), Some(1), Some(40), Some(0), Some(1.0)),
        ("Off", Some(0), Some(0), Some(0), Some(10), Some(0), Some(0.0)),
        ("Over", Some(101), Some(0), Some(0), Some(10), Some(0), None),
        ("Fire", Some(0), Some(0), Some(1), Some(20), Some(0), Some(0.2)),
        ("Speed", Some(0), Some(1), Some(0), Some(10), Some(0), Some(0.0)),
        ("Corner", Some(50), Some(0), Some(0), Some(10), Some(1), Some(0.5)),
        ("Finish", None, Some(0), Some(1), Some(20), Some(0), Some(0.2)),
        ("Unsaid", None, None, None, Some(10), None, None),
    ];
    let int = |v: Option<i64>| v.map_or(SqlValue::Null, SqlValue::Int);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, FlickerReduction INTEGER, FlickerReductionBySpeed INTEGER, BrushUseRevision INTEGER, BrushRevision INTEGER, BrushSharpenCorner INTEGER)",
            rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Int(id), SqlValue::Real(40.0), int(row.1), int(row.2), int(row.3), int(row.4), int(row.5)]).collect(),
        ),
    ]);
    let read = read_sut(&db, "steady.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for row in rows {
        let brush = read.manifest.brushes.iter().find(|b| b.name == row.0).unwrap();
        assert_eq!(brush.settings.get("smoothing_strength").map(|v| (v * 1000.0).round() / 1000.0), row.6, "{}", row.0);
    }
    let inker = read.manifest.brushes.iter().find(|b| b.name == "Inker").unwrap();
    let snapshot = inker.to_snapshot().unwrap();
    assert_eq!(snapshot.stabilization.strength, 0.5);
}

#[test]
fn clip_studio_random_vertical_thickness_spans_full_to_its_minimum_height() {
    let thin = |least: u32, on: u32| SqlValue::Blob(make_effector(on, [0, 0, 0, least], &[]));
    let rows = [
        ("Half", 1, 0, 0, thin(50, 0x80)),
        ("Across", 0, 0, 0, thin(50, 0x80)),
        ("Ribbon", 1, 1, 0, thin(50, 0x80)),
        ("Mixed", 1, 0, 0, thin(50, 0x90)),
        ("Faint", 1, 0, 0, thin(1, 0x80)),
    ];
    let read = |rows: &[(&str, i64, i64, i64, SqlValue)]| {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
            (
                "Variant",
                "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushThickness REAL, BrushVerticalThicknes INTEGER, BrushRibbon INTEGER, BrushUseSpray INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushThicknessEffector BLOB, BrushSizeEffector BLOB)",
                rows.iter().zip(1..).map(|(row, id)| vec![
                    SqlValue::Int(id), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Int(row.1), SqlValue::Int(row.2), SqlValue::Int(row.3), SqlValue::Int(0), SqlValue::Int(0),
                    row.4.clone(), SqlValue::Blob(make_effector(0x80, [0, 0, 0, 78], &[])),
                ]).collect(),
            ),
        ]);
        read_sut(&db, "thickness.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
    };
    let random_factors = |snap: &layer_core::BrushSnapshot, target: layer_core::BrushTarget| {
        let random = snap.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Random).unwrap();
        let scale = if target == layer_core::BrushTarget::Aspect { snap.aspect } else { 1.0 };
        [0.0, 0.5, 1.0].map(|u| scale * (random.output_bias + random.output_scale * random.sample(u)))
    };
    let archive = read(&rows);
    let half_direct = archive.imported.pack.brushes[0].painted().unwrap();
    let half_raw = archive.imported.pack.brushes[0].recipe.read("Half").unwrap();
    let layer_core::recipe::Reading::Recipe(half_reopened) = layer_core::recipe::read(layer_core::recipe::write(&half_raw).as_bytes()) else { panic!() };
    let half_saved = layer_core::recipe::compile(&half_reopened, &|_, _| None).unwrap().brush;
    for half in [&half_direct, &half_saved] {
        let heights = random_factors(half, layer_core::BrushTarget::Aspect).map(|aspect| 100.0 / aspect);
        for (height, expected) in heights.into_iter().zip([50.0, 75.0, 100.0]) {
            assert!((height - expected).abs() < 0.1, "{height} {expected}");
        }
        for (size, expected) in random_factors(half, layer_core::BrushTarget::Diameter).into_iter().zip([0.78, 0.89, 1.0]) {
            assert!((size - expected).abs() < 1e-3, "{size} {expected}");
        }
        assert_eq!(half.shape.size_jitter, 0.0);
    }
    let shape = |brush: &layer_ui::brush_pack::PackedBrush| {
        let snap = brush.painted().unwrap();
        (1.0 / snap.aspect, (snap.angle_radians.to_degrees() * 10.0).round() / 10.0)
    };
    assert_eq!(archive.imported.pack.brushes.iter().map(shape).collect::<Vec<_>>(), [(1.0, 0.0), (1.0, -90.0), (1.0, 0.0), (1.0, 0.0), (1.0, 0.0)]);
    assert_eq!(random_factors(&archive.imported.pack.brushes[1].painted().unwrap(), layer_core::BrushTarget::Aspect), random_factors(&half_direct, layer_core::BrushTarget::Aspect));
    let faint_heights = random_factors(&archive.imported.pack.brushes[4].painted().unwrap(), layer_core::BrushTarget::Aspect).map(|aspect| 100.0 / aspect);
    for (height, expected) in faint_heights.into_iter().zip([2.0, 50.5, 100.0]) {
        assert!((height - expected).abs() < 0.1, "{height} {expected}");
    }
}

#[test]
fn textures_reduced_to_fit_keep_their_repeat() {
    let pattern = PsdPattern {
        mode: 1, width: 8192, height: 64, name: "Wide".into(), id: "wide".into(), palette: None, depth: 8,
        channels: vec![vec![128; 8192 * 64]], alpha: None,
    };
    let preset = |name: &str, scale: f64| Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("wide"))))
        .with("textureScale", unit_f(b"#Prc", scale));
    let abr = write_v6_folders(2, &[], &[pattern], &[preset("Half", 50.0), preset("Full", 100.0)], &[], true).unwrap();
    let parsed = read_abr(&abr, "wide.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(parsed.manifest.brushes.iter().map(|b| b.settings["grain_scale"]).collect::<Vec<_>>(), [1.0, 2.0]);
    let Some(SavedBrushTexture::Image { asset, .. }) = &parsed.manifest.brushes[1].texture else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &parsed.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [4096, 32]);
    assert_eq!(parsed.assets.keys().filter(|(kind, _)| *kind == BrushAssetKind::Texture).count(), 1);

    let read = read_sut(&sut_with_material(&clip_material_layer(4400, 8, 8, 0), true), "wide.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 0.5 * 4400.0 / 4096.0).abs() < 1e-6);

    let gray = SourceInterpretation { channels: SourceChannels::Gray, depth: SampleDepth::U8, profile: Default::default(), profile_assumed: false };
    let mut grain = SourceBuilder::new([8192, 16], gray, 1 << 26).unwrap();
    for _ in 0..16 { grain.push_row(&[128; 8192]).unwrap(); }
    let grain_png = encode_paper_png(&grain.finish().unwrap()).unwrap();
    let archive = build_procreate_archive(|b| vec![("name", b.string("Wide")), ("textureScale", super::plist::Value::Real(0.5))], 100_000);
    let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64), ("Grain.png", &grain_png, 0, grain_png.len() as u64)]);
    let read = read_procreate(&mut Cursor::new(&zip), "wide.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(read.manifest.brushes[0].settings["grain_scale"], 1.0);
}

#[test]
fn tall_reduced_textures_keep_their_repeat() {
    let pattern = PsdPattern {
        mode: 1, width: 3, height: 8192, name: "Tall".into(), id: "tall".into(), palette: None, depth: 8,
        channels: vec![vec![128; 3 * 8192]], alpha: None,
    };
    let preset = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Tall"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("tall"))))
        .with("textureScale", unit_f(b"#Prc", 50.0));
    let abr = write_v6_folders(2, &[], &[pattern], &[preset], &[], true).unwrap();
    let parsed = read_abr(&abr, "tall.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((parsed.manifest.brushes[0].settings["grain_scale"] - 1.0).abs() < 1e-6);

    let read = read_sut(&sut_with_material(&clip_material_layer(8, 4400, 8, 0), true), "tall.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 0.5 * 4400.0 / 4096.0).abs() < 1e-6);

    let gray = SourceInterpretation { channels: SourceChannels::Gray, depth: SampleDepth::U8, profile: Default::default(), profile_assumed: false };
    let mut grain = SourceBuilder::new([3, 8192], gray, 1 << 26).unwrap();
    for _ in 0..8192 { grain.push_row(&[128; 3]).unwrap(); }
    let grain_png = encode_paper_png(&grain.finish().unwrap()).unwrap();
    let archive = build_procreate_archive(|b| vec![("name", b.string("Tall")), ("textureScale", super::plist::Value::Real(0.5))], 100_000);
    let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64), ("Grain.png", &grain_png, 0, grain_png.len() as u64)]);
    let read = read_procreate(&mut Cursor::new(&zip), "tall.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 1.0).abs() < 1e-6);
}

#[test]
fn clip_studio_png_texture_over_4096_is_reduced_instead_of_dropped() {
    let gray_png = lossless_png([4800, 64], SourceChannels::Gray, SampleDepth::U8, &vec![96u8; 4800 * 64]).unwrap();
    let mut pattern = vec![0u8; 6];
    pattern.extend(utf16le("0:data:wide-png"));
    pattern.extend([0, 0]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("WidePng".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, TextureImage BLOB, TextureScale2 REAL)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Blob(pattern.clone()), SqlValue::Real(50.0)]],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![vec![SqlValue::Text("0:data:wide-png".into()), SqlValue::Blob(gray_png)]],
        ),
    ]);
    let read = read_sut(&db, "wide-png.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(!read.notes.contains(&BrushImportNote::SutMissingMaterials));
    let Some(SavedBrushTexture::Image { asset, .. }) = &read.manifest.brushes[0].texture else { panic!("expected reduced PNG texture") };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &read.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [4096, 55]);
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 0.5 * 4800.0 / 4096.0).abs() < 1e-5);

    let rgba_png = lossless_png([4200, 2048], SourceChannels::Rgba, SampleDepth::U8, &vec![80u8; 4200 * 2048 * 4]).unwrap();
    let tar = make_tar(&[("data/tex.png", &rgba_png)]);
    let db_rgba = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("BigRgbaPng".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, TextureImage BLOB, TextureScale2 REAL)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Blob(pattern.clone()), SqlValue::Real(100.0)]],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![vec![SqlValue::Text("0:data:wide-png".into()), SqlValue::Blob(tar)]],
        ),
    ]);
    let read_rgba = read_sut(&db_rgba, "big-rgba.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(!read_rgba.notes.contains(&BrushImportNote::SutMissingMaterials));
    let Some(SavedBrushTexture::Image { asset, .. }) = &read_rgba.manifest.brushes[0].texture else { panic!("expected reduced RGBA PNG texture") };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &read_rgba.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [4096, 1997]);
    assert!((read_rgba.manifest.brushes[0].settings["grain_scale"] - 4200.0 / 4096.0).abs() < 1e-5);

    let mut tight = BrushJobBudget::for_process().with_max_bytes(4 << 20);
    let over_headroom = read_sut(&db_rgba, "tight-rgba.sut", None, &mut tight, &AtomicBool::new(false)).unwrap();
    assert_eq!(over_headroom.manifest.brushes[0].texture, Some(SavedBrushTexture::Off));
    assert!(over_headroom.notes.contains(&BrushImportNote::SutMissingMaterials));

    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let mut body = Vec::with_capacity(4 + data.len());
        body.extend_from_slice(kind);
        body.extend_from_slice(data);
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&layer_core::package::archive::crc32(&body).to_be_bytes());
        out
    };
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&100_000u32.to_be_bytes());
    ihdr.extend_from_slice(&100_000u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    let mut huge_png = b"\x89PNG\r\n\x1a\n".to_vec();
    huge_png.extend_from_slice(&chunk(b"IHDR", &ihdr));
    huge_png.extend_from_slice(&chunk(b"IEND", &[]));
    let db_huge = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("HugePng".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, TextureImage BLOB, TextureScale2 REAL)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Blob(pattern.clone()), SqlValue::Real(100.0)]],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![vec![SqlValue::Text("0:data:wide-png".into()), SqlValue::Blob(huge_png)]],
        ),
    ]);
    let read_huge = read_sut(&db_huge, "huge-png.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(read_huge.manifest.brushes[0].texture, Some(SavedBrushTexture::Off));
    assert!(read_huge.notes.contains(&BrushImportNote::SutMissingMaterials));
}

#[test]
fn photoshop_pattern_over_4096_is_box_resized_instead_of_skipping_pixels() {
    use super::abr::pattern_to_gray;
    let width = 8192u32;
    let height = 8u32;
    let striped: Vec<u8> = (0..(width * height) as usize).map(|i| if i % 2 == 0 { 255 } else { 0 }).collect();
    let pat = PsdPattern {
        mode: 1, width, height, name: "Stripes".into(), id: "stripes".into(), palette: None, depth: 8,
        channels: vec![striped], alpha: None,
    };
    let (dw, dh, px) = pattern_to_gray(&pat).unwrap();
    assert_eq!((dw, dh), (4096, 4));
    assert!(px.iter().all(|&v| v == 128), "box resize averages alternating 255/0 columns to 128, got {:?}", &px[..8]);

    let preset = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Striped"))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("stripes"))))
        .with("textureScale", unit_f(b"#Prc", 50.0));
    let abr = write_v6_folders(2, &[], &[pat], &[preset], &[], true).unwrap();
    let parsed = read_abr(&abr, "stripes.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let Some(SavedBrushTexture::Image { asset, .. }) = &parsed.manifest.brushes[0].texture else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    let paper = stored_paper(id, &parsed.assets[&(BrushAssetKind::Texture, id.into())]).unwrap();
    assert_eq!(paper.extent, [4096, 4]);
    let mut row = vec![0u8; 4096];
    paper.rows().read(0, &mut row).unwrap();
    assert!(row.iter().all(|&v| v == 128), "imported ABR texture keeps averaged mid-gray");
}

#[test]
fn photoshop_texture_depth_varies_only_with_texture_each_tip() {
    let pattern = PsdPattern {
        mode: 1, width: 16, height: 16, name: "Grain".into(), id: "grain".into(), palette: None, depth: 8,
        channels: vec![vec![128; 256]], alpha: None,
    };
    let preset = |mode: &str, each_tip: bool| photoshop_round(mode)
        .with("useTexture", Value::Boolean(true))
        .with("textureBlendMode", en("BlnM", mode))
        .with("textureDepth", unit_f(b"#Prc", 40.0))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("grain"))))
        .with("TxtC", Value::Boolean(each_tip))
        .with("minimumDepth", unit_f(b"#Prc", 25.0))
        .with("textureDepthDynamics", brvr(2, 40.0, 0.0));
    let abr = write_v6_folders(2, &[], &[pattern], &[preset("Mltp", false), preset("Mltp", true), preset("Hght", false), preset("Hght", true)], &[], true).unwrap();
    let parsed = read_abr(&abr, "depth.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let depth = |k: usize| ["grain_depth", "grain_depth@pressure", "grain_depth@random"].map(|key| parsed.manifest.brushes[k].settings.get(key).copied());
    assert_eq!(depth(0), [Some(0.4), None, None]);
    assert_eq!(depth(1), [Some(0.4), Some(0.75), Some(0.4)]);
    let height = |held: f32| [Some((12.0 * (held * 255.0).round() / 255.0 - 1.0) / 4.0), None, None];
    assert_eq!(depth(2), height(0.4));
    assert_eq!(depth(3), height(0.4 * 0.625 * 0.8));
}

#[test]
fn photoshop_textures_lay_down_the_paint_measured_in_photoshop() {
    let pattern = PsdPattern {
        mode: 1, width: 16, height: 16, name: "Grain".into(), id: "grain".into(), palette: None, depth: 8,
        channels: vec![vec![128; 256]], alpha: None,
    };
    let preset = |mode: &str, depth: f64, [brightness, contrast]: [i32; 2], inverted: bool| photoshop_round("Textured")
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("grain"))))
        .with("TxtC", Value::Boolean(true))
        .with("textureBlendMode", en("BlnM", mode))
        .with("textureDepth", unit_f(b"#Prc", depth))
        .with("textureBrightness", Value::Integer(brightness))
        .with("textureContrast", Value::Integer(contrast))
        .with("InvT", Value::Boolean(inverted));
    let read = |bytes: &[u8]| read_abr(bytes, "texture.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let import = |preset: Descriptor| read(&write_v6_folders(2, &[], std::slice::from_ref(&pattern), &[preset], &[], true).unwrap());
    let laid = |read: &ReadBrushArchive, tip: f32, picture: f32| {
        let grain = read.imported.pack.brushes[0].painted().unwrap().grain.unwrap();
        let raw = if grain.invert { 1.0 - picture / 255.0 } else { picture / 255.0 };
        let steepness = if grain.contrast > 0.0 { 1.0 / (1.0 - 0.9 * grain.contrast) } else { 1.0 + grain.contrast };
        let gap = 1.0 - ((raw - 0.5) * steepness + 0.5 + grain.brightness).clamp(0.0, 1.0);
        let (tip, depth) = (tip / 255.0, grain.depth);
        let paint = match grain.mode {
            GrainBlendMode::Multiply => tip * (1.0 - depth * gap),
            GrainBlendMode::Subtract => tip - depth * gap,
            GrainBlendMode::Height => tip * (1.0 + 4.0 * depth) - 4.0 * depth * gap,
            mode => panic!("{mode:?}"),
        };
        255.0 * paint.clamp(0.0, 1.0)
    };
    for (levels, inverted, picture, photoshop) in [
        ([87, 0], false, 8.0, 95.0), ([87, 0], false, 200.0, 255.0), ([-87, 0], false, 104.0, 17.0), ([150, 0], false, 8.0, 158.0),
        ([0, 50], false, 104.0, 81.0), ([0, 50], false, 136.0, 145.0), ([0, -50], false, 8.0, 67.0), ([0, -50], false, 248.0, 188.0),
        ([40, 50], false, 104.0, 161.0), ([40, 50], false, 40.0, 33.0), ([-40, -30], false, 120.0, 82.0), ([-40, -30], false, 248.0, 172.0),
        ([40, 0], true, 8.0, 207.0), ([0, 50], true, 72.0, 238.0),
    ] {
        let imported = import(preset("Mltp", 100.0, levels, inverted));
        let exported = export_abr(&imported.imported.pack, |_, id| Ok(imported.imported.pictures[id].clone())).unwrap();
        for read in [&imported, &read(&exported)] {
            let paint = laid(read, 255.0, picture);
            assert!((paint - photoshop).abs() <= 3.0, "{levels:?}, inverted {inverted}, on {picture}: {paint}, not {photoshop}");
        }
    }
    for (mode, depth, tip, picture, photoshop, within) in [
        ("Hght", 0.0, 255.0, 8.0, 0.0, 3.0), ("Hght", 1.0, 255.0, 8.0, 28.0, 3.0), ("Hght", 5.0, 255.0, 8.0, 148.0, 3.0),
        ("Hght", 5.0, 255.0, 136.0, 20.0, 3.0), ("Hght", 13.0, 255.0, 8.0, 255.0, 3.0), ("Hght", 13.0, 255.0, 152.0, 244.0, 3.0),
        ("Hght", 13.0, 255.0, 248.0, 148.0, 3.0), ("Hght", 13.0, 186.0, 88.0, 201.0, 27.0), ("Hght", 13.0, 142.0, 104.0, 116.0, 27.0),
        ("Hght", 25.0, 255.0, 248.0, 255.0, 3.0), ("linearHeight", 1.0, 255.0, 152.0, 15.0, 3.0), ("linearHeight", 5.0, 255.0, 8.0, 151.0, 3.0),
        ("linearHeight", 5.0, 255.0, 152.0, 63.0, 3.0), ("linearHeight", 10.0, 255.0, 72.0, 240.0, 3.0), ("linearHeight", 13.0, 101.0, 120.0, 82.0, 27.0),
        ("linearHeight", 13.0, 142.0, 104.0, 130.0, 27.0), ("Sbtr", 100.0, 255.0, 8.0, 247.0, 3.0), ("Sbtr", 100.0, 255.0, 248.0, 7.0, 3.0),
        ("Sbtr", 50.0, 224.0, 72.0, 188.0, 3.0),
    ] {
        let paint = laid(&import(preset(mode, depth, [0, 0], false)), tip, picture);
        assert!((paint - photoshop).abs() <= within, "{mode} at {depth} %, tip {tip}, on {picture}: {paint}, not {photoshop}");
    }
}

#[test]
fn brush_sizes_given_in_pixels_import_past_the_slider_limit() {
    let configured = |brush: &PackBrush| {
        brush.to_snapshot().unwrap().diameter
    };
    let sample = AbrSample { id: "tip".into(), width: 64, height: 64, depth: 8, data: vec![200; 64 * 64] };
    let preset = |name: &str, class: &str, px: f64| Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(Descriptor::new(class).with("Dmtr", unit_f(b"#Pxl", px)).with("sampledData", txt("tip"))));
    let abr = write_v6_folders(2, &[sample], &[], &[preset("Large", "sampledBrush", 3072.0), preset("Huge", "computedBrush", 12000.0)], &[], true).unwrap();
    let parsed = read_abr(&abr, "large.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(parsed.manifest.brushes.iter().map(configured).collect::<Vec<_>>(), [3072.0, 10000.0]);

    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Large", "Huge"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER)", [(1, 3072.0), (2, 12000.0)].into_iter().map(|(id, px)| vec![SqlValue::Int(id), SqlValue::Real(px), SqlValue::Int(0)]).collect()),
    ]);
    let read = read_sut(&db, "large.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(read.manifest.brushes.iter().map(configured).collect::<Vec<_>>(), [3072.0, 10000.0]);
}

mod procreate_pressure;

#[test]
fn clip_studio_pressure_graphs_bend_towards_their_middle_points() {
    let graphs = [
        ("Cel", &[(0.0, 0.0), (0.493421, 0.0), (1.0, 1.0)][..], 0.2544),
        ("Pencil", &[(0.0, 0.0), (0.993421, 0.0), (1.0, 1.0)], 0.0877),
        ("Chalk", &[(0.0, 0.0), (0.684211, 0.0), (1.0, 1.0)], 0.1700),
        ("Pastel", &[(0.0, 0.0), (0.881579, 0.122699), (1.0, 1.0)], 0.1648),
        ("Four", &[(0.0, 0.0), (0.164, 0.055), (0.263, 0.828), (1.0, 1.0)], 0.8164),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", graphs.iter().zip(1..).map(|(graph, id)| vec![SqlValue::Text(graph.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB)",
            graphs.iter().zip(1..).map(|(graph, id)| vec![SqlValue::Int(id), SqlValue::Real(80.0), SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], graph.1))]).collect(),
        ),
    ]);
    let read = read_sut(&db, "graphs.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for (name, _, expected) in graphs {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        let got = pressure_response(brush, layer_core::BrushTarget::Diameter, 0.5);
        assert!((got - expected).abs() < 0.002, "{name}: {got}");
    }
}

#[test]
fn clip_studio_fixed_gaps_keep_their_own_pen_response() {
    let (firm, soft) = ([(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)], [(0.0, 0.0), (0.5, 0.2), (1.0, 1.0)]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Fixed", "Auto"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushSizeEffector BLOB, BrushIntervalEffector BLOB)",
            [(1, 0), (2, 2)].into_iter().map(|(id, auto)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Real(25.0), SqlValue::Int(auto),
                SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &firm)), SqlValue::Blob(make_effector(0x10, [40, 0, 0, 0], &soft)),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "gaps.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let brush = |name: &str| read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
    let fixed = brush("Fixed");
    assert_eq!((fixed.settings["spacing"], fixed.settings["spacing@pressure"]), (0.25, 0.6));
    assert!((pressure_response(fixed, layer_core::BrushTarget::Diameter, 0.5) - 0.65).abs() < 0.02);
    assert!((pressure_response(fixed, layer_core::BrushTarget::Spacing, 0.5) - 0.35).abs() < 0.02);
    let auto = brush("Auto");
    assert_eq!((auto.settings["spacing"], auto.settings.get("spacing@pressure")), (0.08, None));
}

#[test]
fn clip_studio_automatic_gaps_follow_the_thin_side_and_the_softness_of_the_tip() {
    let (wide, normal, narrow) = (1, 2, 3);
    let rows = [
        (100.0, 100.0, wide, 0.12), (100.0, 100.0, normal, 0.08), (100.0, 100.0, narrow, 0.04),
        (90.0, 100.0, narrow, 0.05), (80.0, 100.0, wide, 0.18), (60.0, 100.0, narrow, 0.08), (50.0, 100.0, wide, 0.27),
        (40.0, 100.0, narrow, 0.10), (30.0, 100.0, wide, 0.33), (20.0, 100.0, normal, 0.24), (10.0, 100.0, wide, 0.36), (1.0, 100.0, narrow, 0.12),
        (100.0, 30.0, wide, 0.036), (100.0, 30.0, normal, 0.024), (100.0, 30.0, narrow, 0.012), (20.0, 30.0, wide, 0.108),
        (100.0, 1.0, narrow, 0.005),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", (1..=rows.len() as i64).map(|id| vec![SqlValue::Text(id.to_string()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushHardness REAL, BrushThickness REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER)",
            rows.iter().zip(1..).map(|(&(hardness, thickness, gap, _), id)| vec![
                SqlValue::Int(id), SqlValue::Real(100.0), SqlValue::Real(hardness), SqlValue::Real(thickness), SqlValue::Real(10.0), SqlValue::Int(gap),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "gaps.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for (brush, row) in read.manifest.brushes.iter().zip(rows) {
        assert!((brush.settings["spacing"] - row.3).abs() < 1e-4, "{row:?}: {}", brush.settings["spacing"]);
    }
}

mod procreate_path;

#[test]
fn clip_studio_fast_strokes_fall_to_the_velocity_minimum() {
    let speed_flow = make_effector(0x50, [0, 0, 30, 0], &[]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Fixed", "Off", "Full", "Auto"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushIntervalEffector BLOB, BrushFlowEffector BLOB)",
            [(1, 0x40, 42, 0), (2, 0x00, 42, 0), (3, 0x40, 100, 0), (4, 0x40, 42, 2)].into_iter().map(|(id, on, least, auto)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Real(25.0), SqlValue::Int(auto),
                SqlValue::Blob(make_effector(on, [0, 0, least, 0], &[])), SqlValue::Blob(speed_flow.clone()),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "speed.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let factors = |name: &str, target: layer_core::BrushTarget| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        let snap = brush.to_snapshot().unwrap();
        snap.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Speed)
            .map(|m| [0.0, 1.0].map(|t| ((m.output_bias + m.output_scale * m.curve.sample(t)) * 1000.0).round() / 1000.0))
    };
    assert_eq!(factors("Fixed", layer_core::BrushTarget::Spacing), Some([1.0, 0.42]));
    assert_eq!(factors("Fixed", layer_core::BrushTarget::Flow), Some([1.0, 0.3]));
    assert_eq!(factors("Off", layer_core::BrushTarget::Spacing), None);
    assert_eq!(factors("Full", layer_core::BrushTarget::Spacing), None);
    assert_eq!(factors("Auto", layer_core::BrushTarget::Spacing), None);
}

#[test]
fn clip_studio_tip_sequences_keep_repeated_slots() {
    let slot = |key: &str| {
        let path = utf16le(key);
        [&((8 + path.len()) as i32).to_be_bytes()[..], &(path.len() as i32).to_be_bytes(), &path].concat()
    };
    let slots = [&8i32.to_be_bytes()[..], &3i32.to_be_bytes(), &slot("0:data:tip-a"), &slot("0:data:tip-a"), &slot("0:data:tip-b")].concat();
    let material = |grey: u8| make_tar(&[("thumbnail/thumbnail.png", &layer_core::tip_masks::encode_tip_png(8, 8, &[grey; 64]).unwrap())]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Repeat".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushUseWaterColor INTEGER, BrushMixColor REAL, BrushMixColorExtension REAL)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(1), SqlValue::Blob(slots), SqlValue::Int(1), SqlValue::Real(60.0), SqlValue::Real(40.0)]],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![
                vec![SqlValue::Text("0:data:tip-a".into()), SqlValue::Blob(material(0))],
                vec![SqlValue::Text("0:data:tip-b".into()), SqlValue::Blob(material(128))],
            ],
        ),
    ]);
    let read = read_sut(&db, "repeat.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let Some(SavedBrushTip::Images { assets, order: BrushTipOrder::Repeat, .. }) = &read.manifest.brushes[0].tip else { panic!("{:?}", read.manifest.brushes[0].tip) };
    assert_eq!(assets.len(), 3);
    assert!(assets[0] == assets[1] && assets[1] != assets[2]);
    let recipe = pairs::recipes(&read).remove(0);
    assert!(recipe.main.settings.contains_key("pull"));
    assert_eq!((recipe.main.engine, recipe.main.tip.images.len()), (layer_core::recipe::Engine::Stamp, 3));
    assert_eq!(read.assets.keys().filter(|(kind, _)| *kind == BrushAssetKind::Tip).count(), 2);

    let mut written = Vec::new();
    write_capybrushes(&mut written, &read.imported.pack, |_, name| read.imported.pictures.get(name).cloned().ok_or(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_capybrushes(&mut Cursor::new(written), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!((again.pack.brushes[0].recipe.read(""), again.pictures), (Some(recipe), read.imported.pictures));
}

mod procreate_scatter;
mod procreate_strokes;
mod procreate_taper;

fn procreate_brush(fields: Vec<(&'static str, f64)>) -> PackBrush {
    procreate_brush_with(fields, &[])
}

fn procreate_brush_with(fields: Vec<(&'static str, f64)>, files: &[(&str, &[u8])]) -> PackBrush {
    procreate_brush_with_curves(fields, &[], files)
}

fn procreate_brush_with_curves(fields: Vec<(&'static str, f64)>, curves: &[(&'static str, &[(f64, f64)])], files: &[(&str, &[u8])]) -> PackBrush {
    let archive = build_procreate_archive(|b| {
        let mut entries = [vec![("name", b.string("Brush"))], fields.iter().map(|&(key, v)| (key, super::plist::Value::Real(v))).collect()].concat();
        for &(key, points) in curves {
            let points = points.iter().map(|(x, y)| b.string(&format!("{{{x}, {y}}}"))).collect();
            let points = b.array(points);
            entries.push((key, b.object(&["SilicaCurve", "NSObject"], vec![("points", points)])));
        }
        entries
    }, 100_000);
    let entries: Vec<_> = [("Brush.archive", &archive[..])].into_iter().chain(files.iter().copied()).map(|(name, bytes)| (name, bytes, 0, bytes.len() as u64)).collect();
    let zip = build_zip(&entries);
    let read = read_procreate(&mut Cursor::new(&zip), "one.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    read.manifest.brushes.into_iter().next().unwrap()
}

#[test]
fn procreate_moving_grain_turns_with_the_stroke_and_texturized_grain_stays_put() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let grain_of = |application: f64, rotation: f64, orientation: f64| {
        let brush = procreate_brush_with(vec![
            ("textureApplication", application), ("textureZoom", 1.0), ("textureOffsetJitter", 1.0), ("textureRotation", rotation), ("grainOrientation", orientation),
        ], &[("Grain.png", &grain)]);
        let snap = brush.to_snapshot().unwrap();
        let grain = snap.grain.unwrap();
        (grain.scale_with_size, grain.offset_jitter, grain.rotate_with_stroke, brush.settings.get("grain_rotation").map(|r| (r * 1000.0).round() / 1000.0))
    };
    assert_eq!(grain_of(1.0, 1.0, 1.0), (0.0, false, 1.0, None));
    assert_eq!(grain_of(0.0, 1.0, 1.0), (0.0, true, 1.0, None));
    assert_eq!(grain_of(0.0, -1.0, 3.0), (0.0, true, -1.0, Some(-1.571)));
}

#[test]
fn procreate_moving_grain_zoom_runs_from_following_size_to_cropped() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let zoom_of = |mut fields: Vec<(&'static str, f64)>| {
        fields.push(("textureApplication", 0.0));
        let brush = procreate_brush_with(fields, &[("Grain.png", &grain)]);
        brush.to_snapshot().unwrap().options.as_deref().map_or(0.0, |o| o.grain_zoom)
    };
    assert_eq!([1.0, 0.0, 0.25].map(|zoom| zoom_of(vec![("textureZoom", zoom)])), [1.0, 0.0, 0.25]);
    assert_eq!(zoom_of(vec![("textureZoom", 0.25), ("grainDepth", 0.0)]), 0.25);
    let graph = procreate_brush_with_curves(vec![("textureApplication", 0.0), ("textureZoom", 0.25)], &[("dynamicsPressureGrainZoomCurve", &[(0.0, 0.0), (1.0, 1.0)])], &[("Grain.png", &grain)]);
    assert_eq!(graph.options.as_ref().unwrap().grain_zoom, 0.25);
}

#[test]
fn procreate_grain_depth_jitter_varies_depth_at_random() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let opts = |minimum: f64| {
        let brush = procreate_brush_with(vec![("textureApplication", 0.0), ("grainDepth", 1.0), ("grainDepthMinimum", minimum), ("textureDepthTilt", 0.0), ("grainDepthJitter", 0.25)], &[("Grain.png", &grain)]);
        let o = brush.to_snapshot().unwrap().options.unwrap();
        (o.grain_depth_min, o.grain_depth_jitter)
    };
    assert_eq!(opts(0.0), (0.0, 0.25));
    assert_eq!(opts(0.2), (0.2, 0.25));
}

#[test]
fn procreate_randomized_shapes_start_each_stroke_at_a_random_turn() {
    let turn = |randomised: f64| {
        let brush = procreate_brush(vec![("shapeRandomise", randomised), ("shapeRotation", 1.0), ("shapeScatter", 0.2)]);
        let snap = brush.to_snapshot().unwrap();
        let turns: Vec<_> = snap.mappings.iter().filter(|m| m.sensor == layer_core::BrushSensor::StrokeRandom && m.target == layer_core::BrushTarget::Rotation)
            .map(|m| (m.combine, m.curve.sample(0.0) * m.output_scale + m.output_bias, m.curve.sample(1.0) * m.output_scale + m.output_bias)).collect();
        (turns, brush.settings.get("follow_direction").copied(), brush.settings.contains_key("initial_direction"), brush.settings.get("rotation_jitter").copied())
    };
    let (turns, follow, initial, jitter) = turn(1.0);
    assert!(matches!(turns[..], [(layer_core::BrushCombine::Add, low, high)] if low.abs() < 1e-4 && (high - std::f32::consts::TAU).abs() < 1e-3), "{turns:?}");
    assert_eq!((follow, initial, jitter), (Some(1.0), false, Some(0.1)));
    assert!(turn(0.0).0.is_empty());
}

#[test]
fn procreate_lighter_only_jitter_never_darkens() {
    use layer_core::{BrushSensor, BrushTarget};
    let lightness = |darker: f64| {
        let brush = procreate_brush(vec![
            ("dynamicsJitterLightness", 0.25), ("dynamicsJitterDarkness", darker),
            ("dynamicsJitterStrokeLightness", 0.1), ("dynamicsJitterStrokeDarkness", darker),
            ("dynamicsPressureBrightness", 0.5),
        ]);
        let snap = brush.to_snapshot().unwrap();
        let has_pressure = snap.mappings.iter().any(|m| m.target == BrushTarget::Lightness && m.sensor == BrushSensor::Pressure);
        let dark = snap.options.as_deref().map_or([0.0; 2], |o| o.darkness_jitter);
        (has_pressure, snap.color_dynamics.stamp_lightness_jitter, snap.color_dynamics.stroke_lightness_jitter, dark)
    };
    assert_eq!(lightness(0.0), (true, 0.25, 0.1, [0.0, 0.0]));
    assert_eq!(lightness(0.05), (true, 0.25, 0.1, [0.05, 0.05]));
}

#[test]
fn procreate_edges_are_reported_as_approximate_on_brushes_that_mix() {
    let edge_notes = |fields: Vec<(&'static str, f64)>| {
        let archive = build_procreate_archive(|b| [vec![("name", b.string("Brush"))], fields.iter().map(|&(key, v)| (key, super::plist::Value::Real(v))).collect()].concat(), 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_brush_file(&mut Cursor::new(&zip), "edges.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.notes.iter().filter(|n| **n == BrushImportNote::ProcreateEdgesApproximate).count()
    };
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.005), ("dynamicsMix", 0.5)]), 1);
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.005), ("burntEdgesAmount", 0.005), ("dynamicsMix", 0.5)]), 1);
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.8), ("burntEdgesAmount", 0.5)]), 0);
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.0), ("burntEdgesAmount", 0.0), ("dynamicsMix", 0.5)]), 0);
}

#[test]
fn procreate_fast_strokes_get_thinner_and_fainter() {
    let both = procreate_brush(vec![
        ("dynamicsSpeedSize", 0.6), ("dynamicsSpeedOpacity", 0.3), ("dynamicsFalloff", 0.5),
        ("dynamicsPressureSize", 1.0),
    ]);
    assert_eq!(both.settings.get("size@speed"), Some(&0.6));
    assert_eq!(both.settings.get("opacity@speed"), Some(&0.3));
    assert_eq!(both.settings.get("size@pressure"), Some(&1.0));
    assert_eq!(both.options.as_ref().unwrap().run_out, 0.5);
    assert!(curve_keys(&both).is_empty());
    let neg = procreate_brush(vec![("dynamicsSpeedSize", -0.5)]);
    assert_eq!(neg.settings.get("size@speed"), Some(&-0.5));
    assert!(curve_keys(&neg).is_empty());
}

#[test]
fn procreate_grain_height_modes_import_from_both_numberings() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let mode = |fields: Vec<(&'static str, f64)>| procreate_brush_with(fields, &[("Grain.png", &grain)]).settings.get("grain_mode").copied();
    let as_value = |mode: GrainBlendMode| Some(mode as u8 as f32);
    assert_eq!(mode(vec![("grainBlendMode", 27.0)]), as_value(GrainBlendMode::Height));
    assert_eq!(mode(vec![("grainBlendModeExtended", 28.0), ("grainBlendMode", 27.0)]), as_value(GrainBlendMode::LinearHeight));
    assert_eq!(mode(vec![("grainBlendModeExtended", 30.0)]), as_value(GrainBlendMode::Normal));
    assert_eq!(mode(vec![("grainBlendModeExtended", 31.0)]), as_value(GrainBlendMode::Normal));
    assert_eq!(mode(vec![("grainBlendModeExtended", 29.0)]), as_value(GrainBlendMode::Normal));
    assert_eq!(mode(vec![]), as_value(GrainBlendMode::Multiply));
}

#[test]
fn procreate_stock_tips_and_grains_pick_capy_stand_ins_by_whole_words() {
    use layer_core::paper::{is_builtin_paper_asset, paper_asset_id};
    use layer_core::tip_masks::{is_builtin_stroke_texture, is_builtin_tip};
    use layer_core::{ROUGH_BLOB_TIP_ASSET, SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET, WATERCOLOR_TIP_TEXTURE_ASSET};
    let stock = |key: &'static str, path: &str| {
        let archive = build_procreate_archive(|b| vec![("name", b.string("Stock")), (key, b.string(path))], 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_procreate(&mut Cursor::new(&zip), "stock.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.manifest.brushes.into_iter().next().unwrap()
    };
    let round = |path: &str| {
        let brush = stock("bundledShapePath", path);
        assert_eq!(brush.tip, Some(SavedBrushTip::Round), "{path}");
        brush.settings["hardness"]
    };
    assert_eq!(
        ["Hard", "Medium-Hard", "Medium", "Soft", "Shade"].map(|name| round(&format!("Brush-Preset-{name}.png"))),
        [1.0, 0.75, 0.5, 0.15, 0.15],
    );
    let full_square = layer_core::tip_masks::tip_asset_id(&layer_core::tip_masks::tip_identity(256, 256, &[255; 256 * 256]));
    assert_eq!(stock("bundledShapePath", "Brush-Preset-Blank.png").tip, Some(SavedBrushTip::image(full_square)));
    let image = |path: &str| stock("bundledShapePath", path).tip;
    let builtin = |asset: &str| Some(SavedBrushTip::image(asset.into()));
    assert_eq!(image("My-Burst.jpg"), builtin(SPLATTER_TIP_ASSET));
    assert_eq!(image("My-Halftone.png"), builtin(SCATTERED_DOTS_TIP_ASSET));
    assert_eq!(image("My-Water-Bleed.jpg"), builtin(WATERCOLOR_TIP_TEXTURE_ASSET));
    assert_eq!(image("Procreate_Library/Unknown_Shape.png"), builtin(ROUGH_BLOB_TIP_ASSET));

    let paper = |path: &str| stock("bundledGrainPath", path).texture;
    let builtin_paper = |id: &str| Some(SavedBrushTexture::image(paper_asset_id(id)));
    assert_eq!(paper("My-Board-Coarse.jpg"), builtin_paper("coarse_sanded"));
    assert_eq!(paper("My-Board-Wash.jpg"), builtin_paper("cold_press"));
    assert_eq!(paper("My-Charcoal-Rough.jpg"), builtin_paper("sanded_pastel"));
    assert_eq!(paper("My-Square-Dots.jpg"), builtin_paper("pastel_paper"));
    assert_eq!(paper("My-Worn-Dots.jpg"), builtin_paper("sand"));
    assert_eq!(paper("Procreate_Library/Unknown_Grain.png"), builtin_paper(layer_core::paper::DEFAULT_PAPER));
    assert_eq!(paper("Brush-Preset-Blank.png"), None);

    let mut listed = std::collections::BTreeSet::new();
    for line in super::procreate::STOCK_PICTURES.lines() {
        let [kind, name, picture] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        assert!(listed.insert((kind, name)), "{line}");
        let path = format!("Procreate_Library/{name}");
        let known = is_builtin_tip(picture) || is_builtin_stroke_texture(picture) || is_builtin_paper_asset(picture);
        match (kind, picture) {
            ("texture", "none") => assert_eq!(paper(&path), None, "{line}"),
            ("texture", _) => assert_eq!((known, paper(&path)), (true, Some(SavedBrushTexture::image(picture.into()))), "{line}"),
            _ => assert_eq!((known, image(&path)), (true, builtin(picture)), "{line}"),
        }
    }
}

#[test]
fn procreate_grain_stand_ins_repeat_over_the_canvas_without_bands_or_seams() {
    let uneven = |picture: &str| {
        let (width, height, pixels) = layer_core::tip_masks::builtin_stroke_texture_pixels(picture)?;
        let (width, height) = (width as usize, height as usize);
        let value = |line: usize, along: usize, down: bool| f32::from(pixels[if down { line * width + along } else { along * width + line }]);
        [(height, width, true), (width, height, false)].into_iter().find_map(|(lines, length, down)| {
            let step = |a: usize, b: usize| (0..length).map(|at| (value(a, at, down) - value(b, at, down)).abs()).sum::<f32>() / length as f32;
            let mut steps: Vec<_> = (1..lines).map(|line| step(line - 1, line)).collect();
            steps.sort_by(f32::total_cmp);
            let seam = step(lines - 1, 0) / steps[lines / 2].max(1.0);
            let bands: Vec<_> = (0..8).map(|band| {
                let (from, to) = (band * lines / 8, (band + 1) * lines / 8);
                (from..to).flat_map(|line| (0..length).map(move |at| (line, at))).map(|(line, at)| value(line, at, down)).sum::<f32>() / ((to - from) * length) as f32
            }).collect();
            let band = bands.iter().copied().fold(0.0, f32::max) - bands.iter().copied().fold(255.0, f32::min);
            (band > 85.0 || seam > 3.0).then(|| format!("{picture}: bands {band:.0}, seam {seam:.1}"))
        })
    };
    let listed: std::collections::BTreeSet<_> = super::procreate::STOCK_PICTURES.lines()
        .filter(|line| line.starts_with("texture\t")).filter_map(|line| line.rsplit('\t').next()).collect();
    assert_eq!(listed.into_iter().filter_map(uneven).collect::<Vec<_>>(), Vec::<String>::new());
}

#[test]
fn a_blank_procreate_grain_is_kept_only_when_its_tone_weakens_the_paint() {
    let kept = |fields: &[(&'static str, f64)]| {
        let archive = build_procreate_archive(|b| {
            let mut entries = vec![("name", b.string("Blank")), ("bundledGrainPath", b.string("Brush-Preset-Blank.png"))];
            entries.extend(fields.iter().map(|&(key, value)| (key, super::plist::Value::Real(value))));
            entries
        }, 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_procreate(&mut Cursor::new(&zip), "blank.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.manifest.brushes.into_iter().next().unwrap().texture.is_some()
    };
    assert!(kept(&[("textureBrightness", -0.25)]));
    assert!(kept(&[("textureContrast", -0.36)]));
    assert!(!kept(&[("textureBrightness", 0.75), ("textureContrast", 0.98)]));
    assert!(!kept(&[("textureBrightness", 0.6), ("textureContrast", -0.33)]));
}

#[test]
fn procreate_orientations_turn_shapes_and_grains_by_quarter_turns() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let plain_tex = procreate_brush_with(vec![("textureApplication", 1.0)], &[("Grain.png", &grain)]).texture;
    let turned = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush_with(fields, &[("Grain.png", &grain)]);
        let quarter_turns = |key: &str| (brush.settings.get(key).copied().unwrap_or(0.0) / std::f32::consts::FRAC_PI_2).round();
        (quarter_turns("angle"), quarter_turns("grain_rotation"), brush.texture != plain_tex)
    };
    let shape = |orientation: f64| turned(vec![("shapeOrientation", orientation)]).0;
    assert_eq!([1.0, 2.0, 3.0, 4.0, 5.0].map(shape), [0.0, 2.0, 1.0, -1.0, 0.0]);
    let moving = |key: &'static str, orientation: f64| turned(vec![("textureApplication", 0.0), (key, orientation)]).1;
    assert_eq!([1.0, 2.0, 3.0, 4.0].map(|o| moving("grainOrientation", o)), [0.0, -2.0, -1.0, 1.0]);
    assert_eq!([1.0, 2.0, 3.0, 4.0].map(|o| moving("textureOrientation", o)), [0.0, -2.0, -1.0, 1.0]);
    let texturized = |fields: Vec<(&'static str, f64)>| turned([vec![("textureApplication", 1.0), ("textureInverted", 1.0)], fields].concat());
    assert_eq!(
        [1.0, 2.0, 3.0, 4.0].map(|o| texturized(vec![("textureOrientation", o)])),
        [(0.0, -1.0, false), (0.0, 1.0, false), (0.0, -2.0, false), (0.0, 0.0, false)],
    );
    assert_eq!(texturized(vec![("grainOrientation", 3.0), ("textureOrientation", 1.0)]), (0.0, -1.0, true));
}

#[test]
fn procreate_numbered_render_kinds_and_glaze_pick_overlap_and_wet_mixing() {
    use layer_core::BrushAccumulation::{Capped, Flow, Gradual, Max};
    let render = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush([vec![("dynamicsMix", 0.5)], fields].concat());
        let snap = brush.to_snapshot().unwrap();
        (snap.rendering.accumulation, snap.is_recursive_mixing(), snap.transfer_unset(), snap.wet_mix.dilution > 0.0)
    };
    assert_eq!(
        [0.0, 1.0, 2.0, 3.0].map(|kind| render(vec![("dynamicsRenderType", kind)])),
        [(Flow, true, false, false), (Flow, false, false, false), (Max, false, false, false), (Flow, true, false, true)]
    );
    assert_eq!(render(vec![("dynamicsGlazeType", 2.0), ("renderingRecursiveMixing", 1.0)]), (Max, false, false, false));
    assert_eq!(render(vec![("dynamicsGlaze", 1.0)]), (Flow, false, false, false));
    assert_eq!(render(vec![("dynamicsGlaze", 0.0), ("renderingMaxTransfer", 1.0)]), (Flow, true, false, true));
    assert_eq!(render(vec![("renderingMaxTransfer", 1.0)]), (Max, false, false, true));
    assert_eq!(render(vec![("renderingMaxTransfer", 1.0), ("renderingModulatedTransfer", 1.0)]), (Capped, false, false, true));
    assert_eq!(render(vec![("renderingRecursiveMixing", 1.0), ("renderingMaxTransfer", 1.0)]), (Max, true, true, true));
    assert_eq!(render(vec![("renderingRecursiveMixing", 1.0), ("renderingModulatedTransfer", 1.0)]), (Gradual, true, false, true));
    assert_eq!(render(vec![("dynamicsRenderType", 7.0), ("dynamicsGlaze", 1.0), ("renderingRecursiveMixing", 1.0), ("renderingModulatedTransfer", 1.0)]), (Gradual, true, false, true));
}

#[test]
fn procreate_spacing_jitter_and_speed_decode_independently_without_folding() {
    let spacing_of = |extra: Vec<(&'static str, f64)>| {
        let brush = procreate_brush([vec![("plotSpacingVersion", 1.0), ("plotSpacing", 0.1)], extra].concat());
        let snap = brush.to_snapshot().unwrap();
        let ext = snap.options.as_ref().unwrap();
        let expected_s = layer_core::decode_spacing(0.1);
        assert!((snap.spacing - expected_s).abs() < 1e-6);
        assert_eq!(brush.settings.get("spacing@speed"), None);
        assert_eq!(brush.settings.get("spacing_offset_px"), None);
        (snap.path.spacing_jitter, ext.spacing_speed, ext.legacy_spacing_stride, ext.stride())
    };
    assert_eq!(spacing_of(vec![("plotSpacingJitter", 2.0), ("plotSpacingSpeed", 0.0)]), (0.2, 0.0, false, 1.0));
    assert_eq!(spacing_of(vec![("plotSpacingJitter", 0.0), ("plotSpacingSpeed", 0.5)]), (0.0, 0.05, false, 1.0));
    assert_eq!(spacing_of(vec![("plotSpacingJitter", 2.0), ("plotSpacingSpeed", 0.5)]), (0.2, 0.05, false, 1.0));

    let absent_plain = procreate_brush(vec![("plotSpacing", 0.1)]).to_snapshot().unwrap();
    let ext_plain = absent_plain.options.as_ref().unwrap();
    assert_eq!((ext_plain.legacy_spacing_stride, ext_plain.stride()), (false, 1.0));

    let absent_dual = procreate_brush(vec![("plotSpacing", 0.1), ("dualBlendMode", 0.0)]).to_snapshot().unwrap();
    let ext_dual = absent_dual.options.as_ref().unwrap();
    assert_eq!((ext_dual.legacy_spacing_stride, ext_dual.stride()), (true, std::f32::consts::FRAC_1_SQRT_2));

    let explicit_v1_with_dual = procreate_brush(vec![("plotSpacing", 0.1), ("plotSpacingVersion", 0.8), ("dualBlendMode", 0.0)]).to_snapshot().unwrap();
    let ext_exp = explicit_v1_with_dual.options.as_ref().unwrap();
    assert_eq!((ext_exp.legacy_spacing_stride, ext_exp.stride()), (false, 1.0));

    let with_curve = procreate_brush_with_curves(
        vec![("plotSpacing", 0.1), ("plotSpacingJitter", 2.0)],
        &[("dynamicsPressurePlotSpacingJitter", &[(0.0, 0.25), (1.0, 0.75)])],
        &[],
    ).to_snapshot().unwrap();
    let compiled = with_curve.natural_curves.as_ref().unwrap();
    assert!(compiled.table(layer_core::ResponseChannel::PlotSpacingJitter).is_some());
    assert!((compiled.sample(layer_core::ResponseChannel::PlotSpacingJitter, 0.5) - 0.5).abs() < 1e-2);
    assert_eq!(absent_plain.natural_curves.as_ref().unwrap().sample(layer_core::ResponseChannel::PlotSpacingJitter, 0.5), 1.0);
}

#[test]
fn procreate_tilt_leaves_an_upright_pen_alone_and_acts_only_past_procreates_lean() {
    let snap = |fields: Vec<(&'static str, f64)>| procreate_brush(fields).to_snapshot().unwrap();
    let probe = |s: &layer_core::BrushSnapshot, lean: f32| {
        let mut g = layer_engine::DabGenerator::default();
        g.reset_for_stroke(layer_core::StrokeId(1), s);
        let mut out = Vec::new();
        let pt = layer_core::StrokePoint {
            position: layer_core::Point { x: 64.0, y: 64.0 }, pressure: 1.0,
            tilt: [0.0, lean], twist: 0.0, elapsed_micros: 0,
        };
        g.append(pt, s, &mut out);
        out[0]
    };
    let base = snap(vec![("maxSize", 0.25)]);
    let tilted = snap(vec![
        ("maxSize", 0.25), ("dynamicsTiltSize", 1.0),
        ("dynamicsTiltOpacity", 1.5), ("dynamicsTiltShapeRoundnessMinimum", 0.2),
    ]);
    let upright_size = probe(&base, 0.0).radii[0] * 2.0;
    let d_zero = probe(&tilted, 0.0);
    let d_lean = probe(&tilted, 1.0);
    let reach = layer_core::tilt_reach(1.0, layer_core::DEFAULT_TILT_ANGLE_FRACTION);
    assert!((d_zero.radii[0] * 2.0 - upright_size).abs() < 1.0);
    let expected_size = upright_size + 256.0 * 0.8157 * reach;
    assert!((d_lean.radii[0] * 2.0 - expected_size).abs() < 1.0);
    assert!((d_lean.radii[1] / d_lean.radii[0] - (1.0 - 0.8 * reach)).abs() < 0.02);
    let eff = |s: &layer_core::BrushSnapshot, d: &layer_render::Dab| {
        layer_render::stamp_dab_flow_cap(s.rendering.accumulation, d).0
    };
    assert!(eff(&tilted, &d_lean) < eff(&tilted, &d_zero));
    let wide = snap(vec![("maxSize", 0.25), ("dynamicsTiltSize", 1.0), ("dynamicsTiltOpacity", 1.0), ("dynamicsTiltAngle", 1.0)]);
    let w_mid = probe(&wide, 0.6);
    assert!(w_mid.radii[0] * 2.0 > upright_size && eff(&wide, &w_mid) < 1.0, "a tilt angle of 1 acts from upright");
}

#[test]
fn procreate_paint_that_would_run_out_is_reported_as_approximate() {
    let wet_notes = |fields: &[(&'static str, f64)]| {
        let archive = build_procreate_archive(|b| [vec![("name", b.string("Brush"))], fields.iter().map(|&(key, v)| (key, super::plist::Value::Real(v))).collect()].concat(), 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_brush_file(&mut Cursor::new(&zip), "wet.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.notes.iter().filter(|n| **n == BrushImportNote::ProcreateWetMixApproximate).count()
    };
    let mixing = ("dynamicsMix", 0.5);
    assert_eq!(wet_notes(&[mixing, ("dynamicsLoad", 0.6)]), 1);
    assert_eq!(wet_notes(&[mixing, ("dynamicsLoad", 0.6), ("dynamicsMixSoftening", 0.5)]), 1);
    assert_eq!(wet_notes(&[mixing, ("dynamicsLoad", 1.0)]), 0);
    assert_eq!(wet_notes(&[mixing]), 0);
    assert_eq!(wet_notes(&[("dynamicsLoad", 0.6)]), 0);
    assert_eq!(wet_notes(&[("dynamicsMix", 1.0), ("dynamicsLoad", 0.0), ("dynamicsPressureMix", 0.0)]), 0);
}

#[test]
fn procreate_wet_mix_lays_paint_unless_the_brush_is_only_water() {
    let wet = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        ["dilution", "charge", "attack", "charge_depletion"].map(|key| brush.settings.get(key).map(|v| (v * 1000.0).round() / 1000.0))
    };
    let loaded = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.59), ("dynamicsPressureMix", 0.51), ("dynamicsWetAccumulation", 1.0), ("dynamicsMixSoftening", 0.77), ("plotSpacing", 0.0112)];
    assert_eq!(wet(loaded), [Some(0.8), None, None, None]);
    let watery = vec![("dynamicsMix", 0.95), ("dynamicsLoad", 0.0), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(watery), [Some(0.8), None, None, None]);
    let charged = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.9), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(charged), [Some(0.8), None, None, None]);
    let water = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.0), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(water), [Some(1.0), Some(0.0), Some(0.0), None]);
    let held = |mix, attack| wet(vec![("dynamicsMix", mix), ("dynamicsPressureMix", attack)])[0].unwrap();
    assert!((held(0.6, 0.94) - 0.143).abs() < 0.002, "a strong attack holds thinned paint up");
    assert_eq!([held(0.6, 0.5), held(1.0, 0.5), held(0.1, 0.94)], [0.6, 0.8, 0.1], "a middling attack changes nothing");
}

#[test]
fn procreate_preview_size_pressure_and_tilt_become_the_brush_preview() {
    let preview = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        (brush.options.as_ref().and_then(|o| o.preview).unwrap(), brush.settings.get("size@tilt").copied())
    };
    let (oil, _) = preview(vec![("maxSize", 3.004), ("minSize", 0.0493), ("previewSize", 0.096), ("previewPressureMinimum", 0.324), ("previewPressureScale", 0.679), ("previewTiltEnabled", 1.0), ("previewTiltAngleOffset", 0.524)]);
    assert!((oil.size - 0.096).abs() < 1e-6 && (oil.pressure_min - 0.324).abs() < 1e-6);
    assert!((oil.pressure_scale - 0.679 * 0.5).abs() < 1e-6 && oil.tilt_enabled && (oil.tilt_offset - 0.524).abs() < 1e-6);
    let (plain, _) = preview(vec![]);
    assert_eq!((plain.size, plain.pressure_min, plain.pressure_scale, plain.tilt_enabled), (0.3, 0.0, 0.5, false));
    let (leaning, tilt) = preview(vec![("maxSize", 0.25), ("dynamicsTiltSize", 1.0), ("previewSize", 0.5)]);
    assert_eq!(tilt, None);
    assert_eq!(leaning.size, 0.5);
}

#[test]
fn procreate_size_sits_within_its_saved_range() {
    let shape = layer_core::tip_masks::encode_tip_png(16, 16, &[200; 256]).unwrap();
    let size = |fields: Vec<(&'static str, f64)>, image: bool| {
        let files: &[(&str, &[u8])] = if image { &[("Shape.png", &shape)] } else { &[] };
        (procreate_brush_with(fields, files).settings["size"] * 1000.0).round() / 1000.0
    };
    let paired = |least: f64, most: f64, current: f64| {
        vec![("minSize", least), ("maxSize", most), ("paintSize", current), ("paintOpacity", 1.0), ("plotSpacing", 0.1)]
    };
    assert_eq!(size(paired(0.25, 1.0, 0.5), true), 160.0);
    assert_eq!(size(paired(0.25, 1.0, 0.5), false), 130.512);
    assert_eq!(size(vec![("minSize", 0.25), ("maxSize", 1.0), ("plotSpacing", 0.1)], true), 121.6);
    assert_eq!(size(paired(0.8, 0.5, 0.5), true), 128.0);
    assert_eq!(size(paired(0.25, 1.0, 1.0), true), 256.0);
    assert_eq!(size(paired(0.0, 0.10357453, 0.0), true), 0.5);
    assert_eq!(size(vec![("maxSize", 1.0), ("paintSize", 0.5), ("paintOpacity", 1.0), ("plotSpacing", 0.1)], true), 128.5);
    assert_eq!(size(vec![("maxSize", 4.0), ("paintSize", 1.0), ("paintOpacity", 1.0), ("plotSpacing", 0.0)], true), 256.0);
    assert_eq!(size(vec![("maxSize", 4.0), ("paintSize", 1.0), ("paintOpacity", 1.0), ("plotSpacing", 0.02)], true), 1024.0);
}

#[test]
fn procreate_flow_keeps_its_own_graph_under_any_straight_overall_curve_and_flow_above_full() {
    use layer_core::ResponseChannel::{PressureOverall, TransferModulation};
    const STRAIGHT_THREE: &[(f64, f64)] = &[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)];
    const STRAIGHT_TWO: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 1.0)];
    const TRANSFER: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.326), (1.0, 1.0)];
    let expected = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.478, 0.326], [1.0, 1.0]]).sample(0.478);

    let three_point = procreate_brush_with_curves(
        vec![("dynamicsPressureOpacityTransfer", 1.0)],
        &[("dynamicsPressureOverall", STRAIGHT_THREE), ("dynamicsPressureTransferModulationCurve", TRANSFER)],
        &[],
    ).to_snapshot().unwrap();
    let c3 = three_point.natural_curves.as_ref().unwrap();
    assert!(c3.table(PressureOverall).is_none());
    assert!((c3.sample(TransferModulation, 0.478) - expected).abs() < 1e-6);

    let above_full = procreate_brush_with_curves(
        vec![("dynamicsPressureOpacityTransfer", 1.5)],
        &[("dynamicsPressureOverall", STRAIGHT_TWO), ("dynamicsPressureTransferModulationCurve", TRANSFER)],
        &[],
    ).to_snapshot().unwrap();
    let ca = above_full.natural_curves.as_ref().unwrap();
    assert!(ca.table(PressureOverall).is_none());
    assert!((ca.sample(TransferModulation, 0.478) - expected).abs() < 1e-6);
}

#[test]
fn procreate_flow_keeps_its_own_pressure_graph_under_a_straight_overall_curve() {
    use layer_core::ResponseChannel::{PressureOpacity, PressureOverall, PressureSize, TransferModulation};
    const STRAIGHT: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 1.0)];
    const BENT: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.7), (1.0, 1.0)];
    const TRANSFER: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.326), (1.0, 1.0)];
    let brush = |amount: f64, overall: Option<&'static [(f64, f64)]>| {
        let curves: Vec<_> = [Some(("dynamicsPressureTransferModulationCurve", TRANSFER)), overall.map(|o| ("dynamicsPressureOverall", o))].into_iter().flatten().collect();
        procreate_brush_with_curves(vec![("dynamicsPressureSize", 1.0), ("dynamicsPressureOpacity", 0.5), ("dynamicsPressureOpacityTransfer", amount)], &curves, &[])
    };
    let transfer_tbl = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.478, 0.326], [1.0, 1.0]]);
    let bent_tbl = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.478, 0.7], [1.0, 1.0]]);

    let own = brush(1.0, Some(STRAIGHT)).to_snapshot().unwrap();
    let own_c = own.natural_curves.as_ref().unwrap();
    assert!(own_c.table(PressureOverall).is_none());
    assert_eq!(own_c.sample_with_overall(PressureSize, 0.478), 0.478);
    assert_eq!(own_c.sample_with_overall(PressureOpacity, 0.478), 0.478);
    assert!((own_c.sample(TransferModulation, 0.478) - transfer_tbl.sample(0.478)).abs() < 1e-6);
    assert_eq!(brush(0.0, Some(STRAIGHT)).settings.get("flow@pressure"), Some(&0.0));
    assert!((brush(1.0, None).to_snapshot().unwrap().natural_curves.as_ref().unwrap().sample(TransferModulation, 0.478) - transfer_tbl.sample(0.478)).abs() < 1e-6);

    let bent = brush(1.0, Some(BENT)).to_snapshot().unwrap();
    let bent_c = bent.natural_curves.as_ref().unwrap();
    assert!(bent_c.table(PressureOverall).is_some());
    let expected_composed = transfer_tbl.sample(bent_tbl.sample(0.478));
    assert!((bent_c.sample_with_overall(TransferModulation, 0.478) - expected_composed).abs() < 1e-6);
}

#[test]
fn procreate_opacity_range_preserves_bounds_and_raw_paired_slider() {
    let inspect = |fields| {
        let brush = procreate_brush(fields);
        let snap = brush.to_snapshot().unwrap();
        let ext = snap.options.as_ref().unwrap();
        let r = |v: f32| (v * 1000.0).round() / 1000.0;
        (r(snap.opacity), [snap.bounds.minimum_opacity, snap.bounds.maximum_opacity], ext.tool_pairs[0].map(|pair| r(pair.opacity)))
    };
    assert_eq!(inspect(vec![("minOpacity", 0.25), ("maxOpacity", 0.6), ("paintSize", 0.5), ("paintOpacity", 1.0)]), (1.0, [0.25, 0.6], Some(1.0)));
    assert_eq!(inspect(vec![("minOpacity", 0.25), ("maxOpacity", 0.6), ("paintSize", 0.5), ("paintOpacity", 0.4)]), (0.4, [0.25, 0.6], Some(0.4)));
    assert_eq!(inspect(vec![("minOpacity", 0.25), ("maxOpacity", 0.6), ("paintOpacity", 0.4)]), (1.0, [0.25, 0.6], None));
    assert_eq!(inspect(vec![("minOpacity", 0.8), ("maxOpacity", 0.6), ("paintSize", 0.5), ("paintOpacity", 0.9)]), (0.9, [0.8, 0.6], Some(0.9)));
}

#[test]
fn procreate_brushes_without_taper_stay_untapered() {
    let opts = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        assert_eq!(brush.settings.get("taper"), Some(&(TaperMode::Off as u8 as f32)));
        brush.options.unwrap()
    };
    let zeros = |except: &[&str]| [
        "pencilTaperStartLength", "pencilTaperEndLength", "pencilTaperOpacity", "pencilTaperSize",
        "taperStartLength", "taperEndLength", "taperOpacity", "taperSize",
    ].into_iter().filter(|key| !except.contains(key)).map(|key| (key, 0.0)).collect::<Vec<_>>();
    let all_zero = opts(zeros(&[]));
    assert_eq!((all_zero.touch_taper, all_zero.pen_taper, all_zero.taper_clock), (None, None, None));
    let pencil = [zeros(&["pencilTaperStartLength", "pencilTaperSize"]), vec![("pencilTaperStartLength", 0.2), ("pencilTaperSize", 1.0)]].concat();
    let p_opts = opts(pencil);
    assert_eq!(p_opts.pen_taper, Some([0.2, 0.0, 1.0, 0.0, 0.0]));
    assert_eq!(p_opts.taper_clock, Some(layer_core::TaperClock::Classic));
}

#[test]
fn clip_studio_random_size_stays_under_the_chosen_size() {
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Limited", "Pressed", "Spray", "Tapered", "Pressed tapered"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB, BrushUseSpray INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL)",
            [(1, 0x80, 0, 0), (2, 0x90, 0, 0), (3, 0x80, 1, 0), (4, 0x80, 0, 1), (5, 0x90, 0, 1)].into_iter().map(|(id, on, spray, ends)| vec![
                SqlValue::Int(id), SqlValue::Real(100.0), SqlValue::Blob(make_effector(on, [50, 0, 0, 60], &[])), SqlValue::Int(spray), SqlValue::Int(ends), SqlValue::Int(ends), SqlValue::Real(20.0),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "random.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let range_of = |snap: &layer_core::BrushSnapshot| {
        let (low, high) = snap.target_range(layer_core::BrushTarget::Diameter);
        ((low * 10.0).round() / 10.0, (high * 10.0).round() / 10.0, snap.shape.size_jitter)
    };
    let snap = |name: &str| read.manifest.brushes.iter().find(|b| b.name == name).unwrap().to_snapshot().unwrap();
    assert_eq!(range_of(&snap("Limited")), (60.0, 100.0, 0.0));
    assert_eq!(range_of(&snap("Pressed")), (30.0, 100.0, 0.0));
    assert_eq!(range_of(&snap("Spray")), (60.0, 100.0, 0.0));
    assert_eq!(range_of(&snap("Tapered")), (60.0, 100.0, 0.0));
    let pressed_tapered = snap("Pressed tapered");
    assert_eq!(range_of(&pressed_tapered), (30.0, 100.0, 0.0));
    assert_eq!(pressed_tapered.taper.mode, TaperMode::Fixed);
    assert!(layer_engine::can_taper(&pressed_tapered));
    let packed = read.imported.pack.brushes.iter().find(|b| b.name == "Pressed tapered").unwrap().painted().unwrap();
    assert_eq!(range_of(&packed), (30.0, 100.0, 0.0));
    assert_eq!(packed.taper.mode, TaperMode::Fixed);
    assert!(layer_engine::can_taper(&packed));
}

mod procreate_color;

#[test]
fn clip_studio_ribbons_run_along_the_stroke_as_one_strip() {
    let tiles: BTreeMap<String, (u32, u32)> = [("a", (8, 4)), ("b", (4, 2)), ("c", (8, 4)), ("thin", (1, 8))].map(|(name, size)| (name.to_string(), size)).into_iter()
        .chain((0..10).map(|i| (format!("long{i}"), (512, 100)))).collect();
    let ink = |(w, h): (u32, u32)| (0..w * h).map(|i| (i * 29 + w) as u8).collect::<Vec<_>>();
    let long: Vec<String> = (0..10).map(|i| format!("long{i}")).collect();
    let named = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
    let rows = [
        ("Flat", named(&["a"]), 90.0, 0, 0, Some(2.0)),
        ("Down", named(&["a"]), 0.0, 0, 0, Some(0.5)),
        ("Upside", named(&["a"]), 270.0, 0, 0, Some(2.0)),
        ("Pair", named(&["a", "b"]), 90.0, 0, 0, Some(4.0)),
        ("Back", named(&["a", "b", "c"]), 90.0, 1, 0, Some(8.0)),
        ("Thin", named(&["thin"]), 90.0, 0, 0, Some(0.25)),
        ("Long", long, 90.0, 0, 0, Some(51.13)),
        ("Spray", named(&["a"]), 90.0, 0, 1, None),
        ("Bare", vec![], 90.0, 0, 0, None),
    ];
    let pattern = |names: &[String]| names.iter().fold(vec![0u8; 6], |blob, name| [blob, utf16le(&format!("0:data:{name}")), vec![0, 0]].concat());
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushRibbon INTEGER, BrushRotation REAL, BrushPatternOrderType INTEGER, BrushUseSpray INTEGER, BrushInterval REAL)",
            rows.iter().zip(1..).map(|(row, id)| vec![
                SqlValue::Int(id), SqlValue::Real(30.0), SqlValue::Int(1), SqlValue::Blob(pattern(&row.1)), SqlValue::Int(1), SqlValue::Real(row.2), SqlValue::Int(row.3), SqlValue::Int(row.4), SqlValue::Real(40.0),
            ]).collect(),
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            tiles.iter().map(|(name, &(w, h))| {
                let paper: Vec<u8> = ink((w, h)).iter().map(|ink| 255 - ink).collect();
                vec![SqlValue::Text(format!("0:data:{name}")), SqlValue::Blob(layer_core::tip_masks::encode_tip_png(w, h, &paper).unwrap())]
            }).collect(),
        ),
    ]);
    let read = read_sut(&db, "ribbons.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let mut strips = BTreeMap::new();
    for (brush, row) in read.manifest.brushes.iter().zip(&rows) {
        let snap = brush.to_snapshot().unwrap();
        let grain = snap.grain.as_ref().filter(|_| snap.stamp_grain_eligibility().follows_stroke());
        assert_eq!(grain.map(|grain| (grain.repeat_length * 100.0).round() / 100.0), row.5, "{}", row.0);
        let Some(grain) = grain else {
            assert_eq!((brush.settings["spacing"], brush.settings["angle_follow"]), (0.4, 0.0), "{}", row.0);
            continue;
        };
        assert_eq!((snap.diameter, snap.aspect, snap.angle_radians, snap.shape.follow_direction, grain.texture_width), (30.0, 1.0, 0.0, 1.0, 1.0), "{}", row.0);
        assert_eq!(snap.rendering.accumulation, layer_core::BrushAccumulation::Max, "{}", row.0);
        assert!(snap.spacing < 0.05 && grain.start_at_stroke_start && !grain.repeat_across, "{}", row.0);
        let Some(SavedBrushTexture::Image { asset, color: None }) = &brush.texture else { panic!("{} has no one-ink strip", row.0) };
        let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
        let image = stored_paper(id, &read.assets[&(BrushAssetKind::Texture, id.into())]).unwrap();
        let (along, across, ink) = layer_ui::paper_library::texture_mask(&image).unwrap();
        strips.insert(row.0, (along, across, ink.to_vec()));
    }
    let (a, b, c) = (ink((8, 4)), ink((4, 2)), ink((8, 4)));
    assert_eq!(strips["Flat"], (8, 4, a.clone()));
    let turned = |of: &dyn Fn(usize, usize) -> usize, w: usize, h: usize| (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| a[of(x, y)]).collect::<Vec<_>>();
    assert_eq!(strips["Down"], (4, 8, turned(&|x, y| x * 8 + 7 - y, 4, 8)));
    assert_eq!(strips["Upside"], (8, 4, turned(&|x, y| (3 - y) * 8 + 7 - x, 8, 4)));
    let row_of = |y: usize| [a[y * 8..][..8].to_vec(), (0..8).map(|x| b[y / 2 * 4 + x / 2]).collect(), c[y * 8..][..8].to_vec()];
    assert_eq!(strips["Pair"], (16, 4, (0..4).flat_map(|y| row_of(y)[..2].concat()).collect()));
    assert_eq!(strips["Back"], (32, 4, (0..4).flat_map(|y| [&row_of(y)[..], &row_of(y)[1..2]].concat().concat()).collect()));
    let thin = ink((1, 8));
    assert_eq!(strips["Thin"], (2, 8, (0..8).flat_map(|y| [thin[y], thin[y]]).collect()));
    let long_tile = box_resize_gray(512, 100, &ink((512, 100)), 409, 80);
    let long_strip: Vec<u8> = (0..80).flat_map(|y| std::iter::repeat_n(&long_tile[y * 409..(y + 1) * 409], 10).flatten().copied()).collect();
    assert_eq!(strips["Long"], (4090, 80, long_strip));
}

#[test]
fn clip_studio_ribbons_keep_their_fixed_taper_length() {
    let pattern = [vec![0u8; 6], utf16le("0:data:chain"), vec![0, 0]].concat();
    let tip = layer_core::tip_masks::encode_tip_png(40, 200, &[255; 40 * 200]).unwrap();
    let rising = make_effector(0x10, [0, 0, 0, 0], &[(0.0, 0.0), (1.0, 1.0)]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Chain".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushRibbon INTEGER, BrushRotation REAL, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL, BrushInLengthUnit INTEGER)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Blob(rising), SqlValue::Int(1), SqlValue::Blob(pattern), SqlValue::Int(1), SqlValue::Real(0.0), SqlValue::Int(1), SqlValue::Int(0), SqlValue::Real(60.0), SqlValue::Int(0)]],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:chain".into()), SqlValue::Blob(tip)]]),
    ]);
    let read = read_sut(&db, "tapered-ribbon.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let brush = &read.manifest.brushes[0];
    let snap = brush.to_snapshot().unwrap();
    assert_eq!(snap.taper.mode, TaperMode::Fixed);
    assert_eq!(snap.diameter, 30.0);
    assert!((snap.taper.fixed_widths[0] * snap.diameter - 60.0).abs() < 1e-3, "{}", snap.taper.fixed_widths[0] * snap.diameter);
}

mod procreate_sources;

#[test]
fn clip_studio_tips_blended_by_darken_never_build_up_within_a_stroke() {
    let rows = [
        ("Darken", 1, 1, 0, 0, 0),
        ("Plain", 0, 1, 0, 0, 0),
        ("Round", 1, 0, 0, 0, 0),
        ("Spray", 1, 1, 1, 0, 0),
        ("Wet", 1, 1, 0, 1, 0),
        ("Shifting", 1, 1, 0, 0, 1),
    ];
    let pattern = [vec![0u8; 6], utf16le("0:data:block"), vec![0, 0]].concat();
    let tip = layer_core::tip_masks::encode_tip_png(64, 64, &[255; 64 * 64]).unwrap();
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushBlendPatternByDarken INTEGER, CompositeMode INTEGER, \
             BrushUseVectorEraser INTEGER, BrushEraseAllLayer INTEGER, BrushUseWaterColor INTEGER, BrushUseWaterEdge INTEGER, BrushUseSpray INTEGER, BrushRibbon INTEGER, BrushChangePatternColor INTEGER)",
            rows.iter().zip(1..).map(|(row, id)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Int(row.2), SqlValue::Blob(pattern.clone()), SqlValue::Int(row.1), SqlValue::Int(0),
                SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(row.4), SqlValue::Int(0), SqlValue::Int(row.3), SqlValue::Int(0), SqlValue::Int(row.5),
            ]).collect(),
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:block".into()), SqlValue::Blob(tip)]]),
    ]);
    let read = read_sut(&db, "darken.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let overlap = |name: &str| read.manifest.brushes.iter().find(|b| b.name == name).unwrap().settings.get("overlap").copied();
    let [max, uniform, flow] = [layer_core::BrushAccumulation::Max, layer_core::BrushAccumulation::Uniform, layer_core::BrushAccumulation::Flow].map(|overlap| Some(overlap as u8 as f32));
    assert_eq!(rows.map(|row| overlap(row.0)), [max, uniform, max, uniform, flow, uniform]);
}

#[test]
fn clip_studio_density_adjusted_by_gap_thins_every_stamp_by_three_gaps() {
    let measured = [
        (30, 2, 0, 100, 0, 0, "stamps", 4), (30, 10, 0, 100, 0, 0, "stamps", 23), (30, 20, 0, 100, 0, 0, "stamps", 46), (30, 50, 0, 100, 0, 0, "stamps", 76), (10, 10, 0, 100, 0, 0, "stamps", 7),
        (60, 10, 0, 100, 0, 0, "stamps", 46), (100, 2, 0, 100, 0, 0, "stamps", 15), (100, 10, 0, 100, 0, 0, "stamps", 76), (100, 50, 0, 100, 0, 0, "stamps", 255), (30, 0, 3, 100, 0, 0, "stamps", 9),
        (30, 0, 2, 100, 0, 0, "stamps", 18), (30, 0, 1, 100, 0, 0, "stamps", 27), (30, 10, 0, 30, 0, 0, "stamps", 76), (30, 10, 0, 100, 1, 0, "stamps", 76), (30, 10, 0, 100, 0, 1, "stamps", 23),
        (30, 5, 0, 30, 0, 0, "stamps", 38), (30, 10, 0, 100, 0, 0, "spray", 23), (30, 0, 2, 100, 0, 0, "spray", 18), (30, 10, 0, 100, 0, 0, "ribbon", 76),
    ];
    for (density, gap, auto, thickness, darken, mixing, kind, level) in measured {
        let variant = [1, 100, density, gap, auto, thickness, darken, mixing, 0, 0, 0, 0, i64::from(kind == "spray"), 1, i64::from(kind == "ribbon"), 100, 20].map(SqlValue::Int).to_vec();
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Pen".into()), SqlValue::Int(1)]]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushFlow REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushThickness REAL, BrushBlendPatternByDarken INTEGER, \
             BrushUseWaterColor INTEGER, CompositeMode INTEGER, BrushUseVectorEraser INTEGER, BrushEraseAllLayer INTEGER, BrushUseWaterEdge INTEGER, BrushUseSpray INTEGER, BrushAdjustFlowByInterval INTEGER, \
             BrushRibbon INTEGER, BrushHardness REAL, BrushSpraySize REAL)", vec![variant]),
        ]);
        let read = read_sut(&db, "gap.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let brush = read.imported.pack.brushes[0].painted().unwrap();
        assert!((brush.flow * 255.0 - level as f32).abs() <= 1.0, "{kind} density {density} gap {gap} auto {auto} thickness {thickness}: {} for {level}", brush.flow * 255.0);
        assert_eq!(brush.wet_mix.mix_as_one, mixing == 1);
    }
}

#[test]
fn a_clip_studio_brush_keeps_its_anti_aliasing_level() {
    use layer_core::AntiAliasingStrength::{Medium, Strong, Weak};
    let pattern = [vec![0u8; 6], utf16le("0:data:block"), vec![0, 0]].concat();
    let tip = layer_core::tip_masks::encode_tip_png(64, 64, &[255; 64 * 64]).unwrap();
    for (pictured, level, expected) in [
        (0, 0, (false, Weak)), (0, 1, (true, Weak)), (0, 2, (true, Medium)), (0, 3, (true, Strong)), (0, 4, (true, Weak)),
        (1, 0, (true, Weak)), (1, 1, (true, Weak)), (1, 2, (true, Medium)), (1, 3, (true, Strong)),
    ] {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Pen".into()), SqlValue::Int(1)]]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, AntiAlias INTEGER)",
                vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(pictured), SqlValue::Blob(pattern.clone()), SqlValue::Int(level)]]),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:block".into()), SqlValue::Blob(tip.clone())]]),
        ]);
        let read = read_sut(&db, "edge.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let rendering = read.manifest.brushes[0].to_snapshot().unwrap().rendering;
        assert_eq!((rendering.anti_aliasing, rendering.anti_aliasing_strength), expected, "pictured={pictured} level={level}");
        let noted: &[_] = if (pictured, level) == (1, 0) { &[BrushImportNote::SutPixelEdgesLeftOff] } else { &[] };
        assert_eq!(read.notes, noted, "pictured={pictured} level={level}");
    }
}

#[test]
fn a_clip_studio_watercolor_edge_is_left_off_with_a_note() {
    let read = |edge: i64| {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Wash".into()), SqlValue::Int(1)]]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseWaterEdge INTEGER)", vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(edge)]]),
        ]);
        read_sut(&db, "wash.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
    };
    let (edged, plain) = (read(1), read(0));
    assert_eq!(edged.notes, [BrushImportNote::SutWatercolorEdgesLeftOff]);
    assert_eq!(edged.manifest.brushes[0].to_snapshot().unwrap().rendering.wet_edge, 0.0);
    assert!(plain.notes.is_empty());
}

mod procreate_grain;

#[test]
fn procreate_dabs_without_bleed_keep_their_full_coverage() {
    let shape = layer_core::tip_masks::encode_tip_png(8, 8, &[255; 64]).unwrap();
    let pack = procreate_brush_with_curves(
        vec![("maxSize", 0.25), ("paintSize", 1.0), ("paintOpacity", 1.0), ("plotSpacing", 0.2)], &[], &[("Shape.png", &shape)],
    );
    let points: Vec<_> = (0..3).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 40.0 + i as f32 * 40.0, y: 40.0 },
        pressure: 1.0, elapsed_micros: i * 8000, tilt: [0.0; 2], twist: 0.0,
    }).collect();
    let mut stroke = layer_core::Stroke::new(
        layer_core::StrokeId(12), layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush, pack.to_snapshot().unwrap(), points,
    ).unwrap();
    stroke.pen_up = true;
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    assert!(dabs.len() >= 2);
    assert!(dabs.iter().all(|dab| dab.material[3] == 0.0), "{:?}", dabs[0].material);
}

#[test]
fn procreate_bleed_and_first_group_moving_grain_turn_follow_equations() {
    let shape = layer_core::tip_masks::encode_tip_png(8, 8, &[255; 64]).unwrap();
    let grain = layer_core::tip_masks::encode_tip_png(8, 8, &(0..64).map(|i| (i * 4) as u8).collect::<Vec<_>>()).unwrap();
    let pack = procreate_brush_with_curves(
        vec![
            ("textureApplication", 0.0), ("textureOffsetJitter", 0.0), ("textureScale", 1.0),
            ("textureRotation", 0.5), ("shapeRotation", 1.0), ("minSize", 0.0), ("maxSize", 0.25),
            ("paintSize", 1.0), ("paintOpacity", 1.0), ("plotSpacingVersion", 1.0), ("plotSpacing", 0.2),
            ("dynamicsPressureSize", 0.0), ("dynamicsPressureOpacity", 0.0), ("plotSmoothing", 0.0),
            ("dynamicsPressureBleed", 0.5), ("dynamicsTiltBleed", 0.5), ("bleedTiltAngle", 0.5),
        ],
        &[],
        &[("Shape.png", &shape), ("Grain.png", &grain)],
    );
    let brush = pack.to_snapshot().unwrap();
    let points: Vec<_> = (0..3).map(|i| layer_core::StrokePoint {
        position: layer_core::Point { x: 40.0 + i as f32 * 40.0, y: 40.0 },
        pressure: 0.4, elapsed_micros: i * 8000, tilt: [0.0; 2], twist: 0.0,
    }).collect();
    let mut stroke = layer_core::Stroke::new(
        layer_core::StrokeId(11), layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush, brush.clone(), points,
    ).unwrap();
    stroke.pen_up = true;
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    assert!(dabs.len() >= 2);
    let b0 = (0.5_f64.powf(1.0 / 2.2) as f32).powf(2.2);
    let b1 = b0 * (1.0 / 1024.0);
    assert!((dabs[0].material[3] - (b0 + b1)).abs() < 1e-4, "bleed={}", dabs[0].material[3]);
    assert!((dabs[0].contact[3] - (b0 * 0.4 + b1) / (b0 + b1)).abs() < 1e-3);
    let expected_turn = 0.5 * (std::f32::consts::FRAC_PI_4 + brush.angle_radians);
    assert!((dabs[0].previous_contact[2] - expected_turn).abs() < 1e-3, "first group grain turn={}", dabs[0].previous_contact[2]);
    assert!((dabs[0].previous_contact[2] - dabs[1].previous_contact[2]).abs() < 1e-3);
}

#[test]
fn clip_studio_random_rotation_turns_a_quarter_either_way_at_half_strength() {
    let rows = [(1, 0xc3, 50.0, 0, 0), (2, 0xc3, 100.0, 0, 0), (3, 0x43, 50.0, 0, 0), (4, 0xc3, 50.0, 1, 0), (5, 0xc3, 50.0, 0, 1)];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().map(|r| vec![SqlValue::Text(format!("Brush {}", r.0)), SqlValue::Int(r.0)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushRotation REAL, BrushRotationEffector INTEGER, BrushRotationRandomScale REAL, BrushUseSpray INTEGER, BrushRibbon INTEGER)",
            rows.iter().map(|&(id, turns, scale, spray, ribbon)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Real(90.0), SqlValue::Int(turns), SqlValue::Real(scale), SqlValue::Int(spray), SqlValue::Int(ribbon),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "turns.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let jitter = |k: usize| read.manifest.brushes[k].settings.get("rotation_jitter").copied();
    let first = &read.manifest.brushes[0];
    let snap = first.to_snapshot().unwrap();
    let quarter = |k: usize| (read.manifest.brushes[k].settings["angle"] - std::f32::consts::FRAC_PI_2).abs() < 1e-6;
    assert_eq!((first.settings.get("angle_follow"), quarter(0), snap.shape.rotation_jitter), (Some(&1.0), true, 0.25));
    assert_eq!((jitter(1), jitter(2), jitter(3), jitter(4)), (Some(0.5), None, Some(0.5), Some(0.5)));
    assert_eq!((quarter(2), quarter(3), quarter(4)), (true, true, true));
}

mod procreate_edges;

#[test]
fn clip_studio_fixed_spray_particle_angles_turn_the_tip() {
    let rows = [(1, 3, 1, 1), (2, 0x81, 1, 1), (3, 3, 0, 1), (4, 3, 1, 0)];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().map(|r| vec![SqlValue::Text(format!("Spray {}", r.0)), SqlValue::Int(r.0)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushSprayDensity INTEGER, BrushRibbon INTEGER, BrushRotation REAL, BrushRotationEffector INTEGER, BrushRotationRandomScale REAL, BrushRotationEffectorInSpray INTEGER, BrushRotationInSpray REAL)",
            rows.iter().map(|&(id, turns, spray, fixed)| vec![
                SqlValue::Int(id), SqlValue::Real(60.0), SqlValue::Int(spray), SqlValue::Real(10.0), SqlValue::Int(12), SqlValue::Int(0), SqlValue::Real(0.0),
                SqlValue::Int(turns), SqlValue::Real(100.0), SqlValue::Int(fixed), SqlValue::Real(90.0),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "particles.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let turn = |k: usize| (read.manifest.brushes[k].settings["angle"], read.manifest.brushes[k].settings.get("rotation_jitter").copied());
    assert!((turn(0).0 - std::f32::consts::FRAC_PI_2).abs() < 1e-6 && turn(0).1.is_none(), "{:?}", turn(0));
    assert_eq!([turn(1), turn(2), turn(3)], [(0.0, Some(1.0)), (0.0, None), (0.0, None)]);
    let without_angle = |k: usize| read.manifest.brushes[k].settings.iter().filter(|(key, _)| key.as_str() != "angle").map(|(k, v)| (k.clone(), *v)).collect::<Vec<_>>();
    assert_eq!(without_angle(0), without_angle(3));
}

#[test]
fn clip_studio_random_spray_directions_keep_their_range() {
    let rows = [
        ("Particles", 3, 0x81, 0.0, Some(50.0), 100.0),
        ("Snow", 3, 0x81, 343.7, Some(2.0), 100.0),
        ("Whole", 0xc3, 0x103, 0.0, Some(100.0), 50.0),
        ("Unset", 3, 0x81, 0.0, None, 100.0),
        ("Turned", 0xc3, 0x103, 90.0, Some(100.0), 50.0),
        ("Facing", 3, 0x83, 0.0, Some(50.0), 100.0),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushSprayDensity INTEGER, BrushRibbon INTEGER, BrushRotation REAL, BrushRotationEffector INTEGER, BrushRotationRandomScale REAL, BrushRotationEffectorInSpray INTEGER, BrushRotationInSpray REAL, BrushRotationRandomInSpray REAL)",
            rows.iter().zip(1..).map(|(row, id)| vec![
                SqlValue::Int(id), SqlValue::Real(60.0), SqlValue::Int(1), SqlValue::Real(10.0), SqlValue::Int(12), SqlValue::Int(0), SqlValue::Real(0.0),
                SqlValue::Int(row.1), SqlValue::Real(row.5), SqlValue::Int(row.2), SqlValue::Real(row.3), row.4.map_or(SqlValue::Null, SqlValue::Real),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "directions.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let turn = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        let round = |v: f32| (v * 1000.0).round() / 1000.0;
        (round(brush.settings["angle"]), brush.settings.get("rotation_jitter").copied().map(round))
    };
    let quarter = (std::f32::consts::FRAC_PI_2 * 1000.0).round() / 1000.0;
    assert_eq!(turn("Particles"), (quarter, Some(0.25)));
    assert_eq!(turn("Snow"), (-0.222, Some(0.01)));
    assert_eq!(turn("Whole"), (0.0, Some(0.25)));
    assert_eq!(turn("Unset"), (0.0, None));
    assert_eq!(turn("Turned"), (0.0, Some(0.5)));
    assert_eq!(turn("Facing"), (0.0, None));
}

#[test]
fn clip_studio_spray_particles_keep_their_own_size_inside_the_spray_width() {
    let random = |on: u32, least: u32| SqlValue::Blob(make_effector(on, [0, 0, 0, least], &[]));
    let rows = [
        ("Split", 120.0, 0, random(0x80, 75), SqlValue::Null),
        ("Edge", 750.0, 0, random(0x80, 84), SqlValue::Null),
        ("Past", 750.0, 0, random(0x80, 83), SqlValue::Null),
        ("Stale", 120.0, 0, random(0, 78), SqlValue::Null),
        ("Linked", 120.0, 1, random(0x80, 75), SqlValue::Null),
        ("Pressure", 120.0, 0, random(0x90, 75), SqlValue::Null),
        ("Speed", 120.0, 0, random(0x40, 75), SqlValue::Null),
        ("Wide", 2000.0, 0, random(0x80, 75), SqlValue::Null),
        ("Thick", 120.0, 0, random(0x80, 75), random(0x80, 50)),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushUseSpray INTEGER, BrushRibbon INTEGER, BrushSpraySize REAL, BrushSpraySizeUnit INTEGER, BrushSpraySizeSyncBrushSize INTEGER, \
             BrushAutoIntervalType INTEGER, BrushSprayUseFixedPoint INTEGER, BrushAdjustFlowByInterval INTEGER, BrushInterval REAL, BrushUseIn INTEGER, BrushUseOut INTEGER, \
             BrushSpraySizeEffector BLOB, BrushSizeEffector BLOB, BrushThickness REAL, BrushVerticalThicknes INTEGER, BrushThicknessEffector BLOB)",
            rows.iter().zip(1..).map(|(row, id)| vec![
                SqlValue::Int(id), SqlValue::Real(row.1), SqlValue::Int(0), SqlValue::Int(1), SqlValue::Int(0), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Int(row.2),
                SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Real(25.0), SqlValue::Int(0), SqlValue::Int(0),
                random(0x80, 50), row.3.clone(), SqlValue::Real(100.0), SqlValue::Int(1), row.4.clone(),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "spray.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let spray = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        ["size", "size_jitter", "spacing", "scatter_across", "scatter_across@random", "scatter_along"]
            .map(|key| brush.settings.get(key).map(|v| (v * 1000.0).round() / 1000.0))
    };
    assert_eq!(spray("Split"), [Some(30.0), Some(0.333), Some(0.333), Some(1.5), Some(0.25), None]);
    assert!(!read.manifest.brushes.iter().find(|b| b.name == "Split").unwrap().settings.contains_key("size@random"));
    assert_eq!(spray("Stale"), [Some(30.0), Some(0.333), Some(0.333), Some(2.0), None, None]);
    assert_eq!(spray("Edge"), [Some(30.0), Some(0.333), Some(0.333), Some(10.5), Some(1.0), None]);
    assert_eq!(spray("Past")[0], Some(40.0));
    assert_eq!(spray("Linked")[0], Some(48.0));
    assert_eq!(spray("Pressure"), [Some(30.0), Some(0.333), Some(0.333), Some(2.0), None, None]);
    let press = read.imported.pack.brushes.iter().find(|b| b.name == "Pressure").unwrap().painted().unwrap();
    assert!(!press.changes(layer_core::BrushTarget::Diameter));
    assert!(press.mappings.iter().any(|m| m.target == layer_core::BrushTarget::ScatterAcross && m.sensor == layer_core::BrushSensor::Pressure));
    assert!(press.mappings.iter().any(|m| m.target == layer_core::BrushTarget::ScatterAcross && m.sensor == layer_core::BrushSensor::Random));
    assert_eq!(spray("Speed")[0], Some(40.0));
    assert_eq!(spray("Wide")[0], Some(40.0));
    assert_eq!(spray("Thick"), spray("Split"));
    let thick = read.imported.pack.brushes.iter().find(|b| b.name == "Thick").unwrap().painted().unwrap();
    let aspect = thick.mappings.iter().find(|m| m.target == layer_core::BrushTarget::Aspect && m.sensor == layer_core::BrushSensor::Random).unwrap();
    assert!((thick.aspect - 1.0).abs() < 1e-6 && (aspect.output_bias - 1.0).abs() < 1e-6 && (aspect.output_scale - 1.0).abs() < 1e-6);
}

#[test]
fn clip_studio_spray_fixed_particles_auto_gap_and_reach_dynamics() {
    let off = SqlValue::Blob(make_effector(0, [0; 4], &[]));
    let random = |least: u32| SqlValue::Blob(make_effector(0x80, [0, 0, 0, least], &[]));
    let arched = [(0.0, 0.0), (0.5, 1.0), (0.8, 1.0), (1.0, 0.5)];
    let tilt_arched = SqlValue::Blob(make_effector_full(40, 0x20, [0; 4], 100, &[], &arched));
    let press_bent = [(0.0, 0.0), (0.75, 0.25), (1.0, 1.0)];
    let press_and_tilt = SqlValue::Blob(make_effector_full(40, 0x30, [20, 0, 0, 0], 100, &press_bent, &arched));
    let press_only = SqlValue::Blob(make_effector_full(40, 0x10, [25, 0, 0, 0], 100, &[(0.0, 0.0), (1.0, 1.0)], &[]));
    let no_taper = SqlValue::Blob(make_taper_targets(&[(1001, 0, 100), (112, 0, 100)]));

    let rows = [
        ("Messy300", 1, 300.0, 100.0, 3, 10.0, -50, 1, no_taper.clone(), off.clone(), tilt_arched.clone()),
        ("AutoWide", 1, 120.0, 40.0, 1, 10.0, 0, 0, SqlValue::Null, random(50), off.clone()),
        ("AutoNormal", 1, 120.0, 40.0, 2, 10.0, 0, 0, SqlValue::Null, random(50), off.clone()),
        ("FixedManual", 1, 120.0, 40.0, 0, 25.0, 0, 0, SqlValue::Null, off.clone(), off.clone()),
        ("FixedR100", 1, 120.0, 40.0, 0, 25.0, 0, 0, SqlValue::Null, random(100), off.clone()),
        ("PressureAndTilt", 1, 100.0, 20.0, 2, 10.0, 0, 1, no_taper.clone(), off.clone(), press_and_tilt),
        ("PressureOnly", 1, 120.0, 40.0, 3, 10.0, 0, 0, SqlValue::Null, off.clone(), press_only),
        ("NonSpray", 0, 120.0, 40.0, 3, 10.0, 0, 0, SqlValue::Null, off, tilt_arched),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(r, id)| vec![SqlValue::Text(r.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushUseSpray INTEGER, BrushRibbon INTEGER, BrushSpraySize REAL, BrushSpraySizeUnit INTEGER, BrushSpraySizeSyncBrushSize INTEGER, \
             BrushAutoIntervalType INTEGER, BrushSprayUseFixedPoint INTEGER, BrushAdjustFlowByInterval INTEGER, BrushInterval REAL, BrushSprayBias REAL, BrushUseIn INTEGER, BrushUseOut INTEGER, \
             BrushInOutTarget BLOB, BrushSpraySizeEffector BLOB, BrushSizeEffector BLOB)",
            rows.iter().zip(1..).map(|(r, id)| vec![
                SqlValue::Int(id), SqlValue::Real(r.2), SqlValue::Int(0), SqlValue::Int(r.1), SqlValue::Int(0), SqlValue::Real(r.3), SqlValue::Int(0), SqlValue::Int(0),
                SqlValue::Int(r.4), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Real(r.5), SqlValue::Real(r.6 as f64), SqlValue::Int(r.7), SqlValue::Int(r.7),
                r.8.clone(), r.9.clone(), r.10.clone(),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "spray-fixed.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let round = |v: f32| (v * 1000.0).round() / 1000.0;
    let settings_of = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        ["size", "size_jitter", "spacing", "scatter_across", "scatter_along", "scatter_bias"]
            .map(|key| brush.settings.get(key).copied().map(round))
    };
    let compiled_of = |name: &str| -> layer_core::BrushSnapshot {
        let packed = read.imported.pack.brushes.iter().find(|b| b.name == name).unwrap();
        let raw = packed.recipe.read(&packed.name).unwrap();
        let written = layer_core::recipe::write(&raw);
        assert!(written.contains("\"version\":1"), "{name} should stay recipe v1: {written}");
        let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("{name} recipe failed validation: {written}");
        };
        let compiled = layer_core::recipe::compile(&reopened, &|_, _| None).unwrap().brush;
        assert_eq!(packed.painted().unwrap(), compiled, "{name} round-trip mismatch");
        compiled
    };
    let measure = |brush: &layer_core::BrushSnapshot, pressure: f32, lean_deg: f32, length: f32| -> (f32, f32, f32) {
        let lean = lean_deg.to_radians();
        let dabs = stroke_dabs(brush, vec![
            layer_core::StrokePoint { position: layer_core::Point { x: 200.0, y: 200.0 }, pressure, tilt: [lean, 0.0], twist: 0.0, elapsed_micros: 0 },
            layer_core::StrokePoint { position: layer_core::Point { x: 200.0 + length, y: 200.0 }, pressure, tilt: [lean, 0.0], twist: 0.0, elapsed_micros: 100_000 },
        ]);
        assert!(dabs.len() >= 100, "need enough dabs to probe spread, got {}", dabs.len());
        let min_d = dabs.iter().map(|d| d.radii[0] * 2.0).fold(f32::INFINITY, f32::min);
        let max_d = dabs.iter().map(|d| d.radii[0] * 2.0).fold(0.0, f32::max);
        let max_y = dabs.iter().map(|d| (d.center.y - 200.0).abs()).fold(0.0, f32::max);
        (min_d, max_d, max_y)
    };

    assert_eq!(settings_of("Messy300"), [Some(100.0), None, Some(0.04), Some(1.5), None, Some(-0.5)]);
    assert_eq!(settings_of("AutoWide"), [Some(30.0), Some(0.333), Some(0.16), Some(2.0), None, Some(0.0)]);
    assert_eq!(settings_of("AutoNormal"), [Some(30.0), Some(0.333), Some(0.107), Some(2.0), None, Some(0.0)]);
    assert_eq!(settings_of("FixedManual"), [Some(40.0), None, Some(0.25), Some(1.5), None, Some(0.0)]);
    assert_eq!(settings_of("FixedR100"), settings_of("FixedManual"));
    assert_eq!(settings_of("PressureAndTilt"), [Some(20.0), None, Some(0.08), Some(2.5), None, Some(0.0)]);
    assert_eq!(settings_of("PressureOnly"), [Some(40.0), None, Some(0.04), Some(1.5), None, Some(0.0)]);

    let messy = compiled_of("Messy300");
    assert_eq!(messy.path.particle_bias, -0.5);
    assert!(!messy.changes(layer_core::BrushTarget::Diameter));
    for (lean, min_reach, max_reach) in [(0.0, 65.0, 75.01), (18.0, 130.0, 150.01), (45.0, 130.0, 150.01), (90.0, 0.0, 0.01)] {
        let (min_d, max_d, max_y) = measure(&messy, 1.0, lean, 1200.0);
        assert!((min_d - 100.0).abs() < 1e-3 && (max_d - 100.0).abs() < 1e-3, "Messy300 lean {lean}: d={min_d}..{max_d}");
        assert!(max_y >= min_reach && max_y <= max_reach, "Messy300 lean {lean}: max_y={max_y} not in {min_reach}..={max_reach}");
    }

    let pt = compiled_of("PressureAndTilt");
    assert!(!pt.changes(layer_core::BrushTarget::Diameter));
    for (p, lean, min_reach, max_reach) in [(1.0, 18.0, 40.0, 50.01), (1.0, 0.0, 20.0, 25.01), (0.0, 18.0, 7.5, 10.01), (0.0, 0.0, 3.5, 5.01)] {
        let (min_d, max_d, max_y) = measure(&pt, p, lean, 500.0);
        assert!((min_d - 20.0).abs() < 1e-3 && (max_d - 20.0).abs() < 1e-3, "PressureAndTilt p={p} lean={lean}: d={min_d}..{max_d}");
        assert!(max_y >= min_reach && max_y <= max_reach, "PressureAndTilt p={p} lean={lean}: max_y={max_y} not in {min_reach}..={max_reach}");
    }

    let po = compiled_of("PressureOnly");
    assert!(!po.changes(layer_core::BrushTarget::Diameter));
    for (p, min_reach, max_reach) in [(1.0, 48.0, 60.01), (0.0, 11.0, 15.01)] {
        let (min_d, max_d, max_y) = measure(&po, p, 0.0, 600.0);
        assert!((min_d - 40.0).abs() < 1e-3 && (max_d - 40.0).abs() < 1e-3, "PressureOnly p={p}: d={min_d}..{max_d}");
        assert!(max_y >= min_reach && max_y <= max_reach, "PressureOnly p={p}: max_y={max_y} not in {min_reach}..={max_reach}");
    }

    let non_spray = compiled_of("NonSpray");
    let (up_min, up_max, up_y) = measure(&non_spray, 1.0, 0.0, 1000.0);
    let (tilt_min, tilt_max, _) = measure(&non_spray, 1.0, 18.0, 1000.0);
    assert!((up_min - 60.0).abs() < 0.1 && (up_max - 60.0).abs() < 0.1 && up_y < 1e-3);
    assert!((tilt_min - 120.0).abs() < 0.1 && (tilt_max - 120.0).abs() < 0.1);
}

#[test]
fn clip_studio_ends_that_change_nothing_do_not_taper() {
    let rising = make_effector(0x10, [0, 0, 0, 0], &[(0.0, 0.0), (1.0, 1.0)]);
    let nothing = make_taper_targets(&[(1001, 0, 100), (112, 0, 100)]);
    let truncated = nothing[..nothing.len() - 4].to_vec();
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Nothing", "Truncated"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL, BrushOutLength REAL, BrushInOutTarget BLOB)",
            [(1, nothing), (2, truncated)].into_iter().map(|(id, targets)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Blob(rising.clone()), SqlValue::Int(1), SqlValue::Int(1), SqlValue::Real(20.0), SqlValue::Real(20.0), SqlValue::Blob(targets),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "ends.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let ends = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        brush.to_snapshot().unwrap().taper_for_input(false).lengths()
    };
    assert_eq!(ends("Nothing"), None);
    assert_eq!(ends("Truncated"), Some([BrushTaper::AUTO_WIDTHS; 2]));
}

#[test]
fn dry_clip_studio_brushes_keep_multiply() {
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Dry", "Mixing", "Other"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, CompositeMode INTEGER, BrushUseWaterColor INTEGER)",
            [(1, 2, 0), (2, 2, 1), (3, 31, 0)].into_iter().map(|(id, mode, mixing)| vec![SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Int(mode), SqlValue::Int(mixing)]).collect(),
        ),
    ]);
    let read = read_sut(&db, "blend.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let blend = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        brush.to_snapshot().unwrap().rendering.blend_mode
    };
    assert_eq!((blend("Dry"), blend("Mixing"), blend("Other")), (BrushBlendMode::Multiply, BrushBlendMode::Normal, BrushBlendMode::Normal));
}

#[test]
fn clip_studio_hue_variation_imports_by_stroke_and_by_tip() {
    let random = |least: i32| SqlValue::Blob(make_effector(0x80, [0, 0, 0, least as u32], &[]));
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Even", "Raised", "Two colours"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSubColor INTEGER, BrushStrokeSubColor INTEGER, BrushChangeStrokeColor INTEGER, BrushStrokeHueChange REAL, BrushChangePatternColor INTEGER, BrushHueChange REAL, BrushHueChangeEffector BLOB)",
            [(1, -100, 0), (2, 10, 0), (3, -100, 50)].into_iter().map(|(id, least, sub)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Int(sub), SqlValue::Int(1), SqlValue::Real(90.0), SqlValue::Int(1), SqlValue::Real(18.0), random(least),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "hue.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let hue = |name: &str| {
        let settings = &read.manifest.brushes.iter().find(|b| b.name == name).unwrap().settings;
        (settings.get("stroke_hue_jitter").copied(), settings.get("stamp_hue_jitter").copied())
    };
    assert_eq!(hue("Even"), (Some(0.25), Some(0.05)));
    assert_eq!(hue("Raised"), (Some(0.25), None));
    assert_eq!(hue("Two colours"), (None, None));
}

#[test]
fn clip_studio_saturation_and_brightness_variation_import_by_stroke_and_by_tip() {
    let random = |least: i32| SqlValue::Blob(make_effector(0x80, [0, 0, 0, least as u32], &[]));
    let rows = [
        ("Even", 0, 0, 1, 1, 35.0, 12.0, 20.0, 8.0, -100),
        ("Raised", 0, 0, 1, 1, 35.0, 12.0, 20.0, 8.0, 10),
        ("Off", 0, 0, 0, 0, 35.0, 12.0, 20.0, 8.0, -100),
        ("Two stroke", 0, 50, 1, 1, 35.0, 12.0, 20.0, 8.0, -100),
        ("Two tip", 50, 0, 1, 1, 35.0, 12.0, 20.0, 8.0, -100),
        ("Out of range", 0, 0, 1, 1, 101.0, 0.0, -5.0, 150.0, -100),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(r, id)| vec![SqlValue::Text(r.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSubColor INTEGER, BrushStrokeSubColor INTEGER, BrushChangeStrokeColor INTEGER, BrushChangePatternColor INTEGER, \
             BrushStrokeSaturationChange REAL, BrushStrokeValueChange REAL, BrushSaturationChange REAL, BrushValueChange REAL, BrushSaturationChangeEffector BLOB, BrushValueChangeEffector BLOB)",
            rows.iter().zip(1..).map(|(r, id)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Int(r.1), SqlValue::Int(r.2), SqlValue::Int(r.3), SqlValue::Int(r.4),
                SqlValue::Real(r.5), SqlValue::Real(r.6), SqlValue::Real(r.7), SqlValue::Real(r.8), random(r.9), random(r.9),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "sat-val.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let got = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        let dyn_ = brush.to_snapshot().unwrap().color_dynamics;
        [
            (brush.settings.get("stroke_saturation_jitter").copied(), dyn_.stroke_saturation_jitter),
            (brush.settings.get("stroke_lightness_jitter").copied(), dyn_.stroke_lightness_jitter),
            (brush.settings.get("stamp_saturation_jitter").copied(), dyn_.stamp_saturation_jitter),
            (brush.settings.get("stamp_lightness_jitter").copied(), dyn_.stamp_lightness_jitter),
        ]
    };
    assert_eq!(got("Even"), [(Some(0.35), 0.35), (Some(0.12), 0.12), (Some(0.2), 0.2), (Some(0.08), 0.08)]);
    assert_eq!(got("Raised"), [(Some(0.35), 0.35), (Some(0.12), 0.12), (None, 0.0), (None, 0.0)]);
    for empty in ["Off", "Two stroke", "Two tip", "Out of range"] {
        assert_eq!(got(empty), [(None, 0.0); 4], "{empty}");
    }
}

#[test]
fn clip_studio_sub_colour_blends_with_the_secondary_colour() {
    let random = |on: u32, least: u32| SqlValue::Blob(make_effector(on, [0, 0, 0, least], &[]));
    let secondary = |db: Vec<u8>| {
        let read = read_sut(&db, "sub.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let painted = read.imported.pack.brushes.iter().map(|b| b.painted().unwrap().color_dynamics);
        read.manifest.brushes.iter().zip(painted).map(|(b, colors)| {
            let jitters = ["stamp_secondary_jitter", "stroke_secondary_jitter", "stroke_hue_jitter"].map(|k| b.settings.get(k).copied());
            assert_eq!(colors.classic_second_color_mix, jitters[..2].iter().any(Option::is_some), "{}", b.name);
            jitters
        }).collect::<Vec<_>>()
    };
    let older = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", (1..=3).map(|id| vec![SqlValue::Text(format!("Old {id}")), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSubColor REAL, BrushSubColorEffector BLOB)",
            [(1, random(0x80, 0)), (2, random(0, 0)), (3, random(0x80, 10))].into_iter().map(|(id, eff)| vec![SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Real(27.0), eff]).collect(),
        ),
    ]);
    assert_eq!(secondary(older), [[Some(0.27), None, None], [None, None, None], [None, None, None]]);
    let newer = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", (1..=2).map(|id| vec![SqlValue::Text(format!("New {id}")), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSubColor REAL, BrushStrokeSubColor REAL, BrushChangeStrokeColor INTEGER, BrushChangePatternColor INTEGER, BrushStrokeHueChange REAL, BrushSubColorEffector BLOB)",
            [(1, 0.0, 77.0, 1, 0), (2, 27.0, 0.0, 0, 0)].into_iter().map(|(id, tip, stroke, by_stroke, by_tip)| vec![
                SqlValue::Int(id), SqlValue::Real(40.0), SqlValue::Real(tip), SqlValue::Real(stroke), SqlValue::Int(by_stroke), SqlValue::Int(by_tip), SqlValue::Real(90.0), random(0x80, 0),
            ]).collect(),
        ),
    ]);
    assert_eq!(secondary(newer), [[None, Some(0.77), None], [None, None, None]]);
}

#[test]
fn clip_studio_brushes_keep_their_screen_size_switch() {
    let brushes = |column: &str, switches: &[Option<i64>]| {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", (1..).zip(switches).map(|(id, _)| vec![SqlValue::Text(format!("Pen {id}")), SqlValue::Int(id)]).collect()),
            (
                "Variant",
                &format!("CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, {column} INTEGER)"),
                (1..).zip(switches).map(|(id, switch)| vec![SqlValue::Int(id), SqlValue::Real(40.0), switch.map_or(SqlValue::Null, SqlValue::Int)]).collect(),
            ),
        ]);
        let read = read_sut(&db, "screen.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let mut written = Vec::new();
        write_capybrushes(&mut written, &read.imported.pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let shared = read_capybrushes(&mut Cursor::new(written), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        [read.imported.pack, shared.pack].map(|pack| pack.brushes.iter().map(|brush| {
            let painted = brush.painted().unwrap();
            assert_eq!(painted.diameter, 40.0);
            painted.sizes_on_screen().then(|| brush.recipe.read("").unwrap().name)
        }).collect::<BTreeSet<_>>())
    };
    for (column, switches, sized) in [("BrushSizeSyncViewScale", &[Some(0), Some(1), Some(2), None][..], Some("Pen 2")), ("Other", &[Some(1)], None)] {
        let expected = BTreeSet::from([None, sized.map(String::from)]);
        assert_eq!(brushes(column, switches), [expected.clone(), expected], "{column}");
    }
}

#[test]
fn fuzz_smoke_mutated_and_truncated_brush_files_never_panic() {
    let cancel = AtomicBool::new(false);
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name: "Seed".into(), set: None, settings: BTreeMap::new(), colors: BTreeMap::new(),
        curves: BTreeMap::new(), tip: Some(SavedBrushTip::Round), second_tip: None, texture: None, brush_type: None, options: None, meta: None,
    });
    let pack = manifest.into_pack().unwrap();
    let mut capy_seed = Vec::new();
    write_capybrushes(&mut capy_seed, &pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let abr_seed = export_abr(&pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let sut_seed = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Pen".into()), SqlValue::Int(1)]]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", vec![vec![SqlValue::Int(1), SqlValue::Real(10.0)]]),
    ]);
    let exercise = |data: &[u8]| {
        let _ = classify_prefix(&data[..data.len().min(8192)], "x.abr");
        let _ = detect_brush_format(&data[..data.len().min(8192)], "x.sutg");
        let mut b = BrushJobBudget::for_process().with_max_bytes(2 << 20);
        let _ = read_capybrushes(&mut Cursor::new(data), &mut b, &cancel);
        let mut b = BrushJobBudget::for_process().with_max_bytes(2 << 20);
        let _ = read_abr(data, "x.abr", &mut b, &cancel);
        let mut b = BrushJobBudget::for_process().with_max_bytes(2 << 20);
        let _ = read_sut(data, "x.sutg", None, &mut b, &cancel);
    };
    for seed in [&capy_seed, &abr_seed, &sut_seed] {
        for cut in [0usize, 1, 2, 4, 8, 16, 32, 64, 128, seed.len() / 2, seed.len().saturating_sub(1)] {
            if cut <= seed.len() { exercise(&seed[..cut]); }
        }
        let step = (seed.len() / 24).max(1);
        for offset in (0..seed.len()).step_by(step) {
            let mut mutated = seed.clone();
            mutated[offset] ^= 0xFF;
            exercise(&mutated);
        }
    }
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    for len in [0usize, 4, 16, 64, 256, 1024] {
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *b = state as u8;
        }
        exercise(&buf);
    }
}

#[test]
fn parser_bounds_patterns_sqlite_sut_keys_folders_and_negative_cache() {
    use super::abr::{pattern_to_gray, sample_to_u8};
    use super::classify::looks_like_abr;
    use super::sut::collect_ordered_nodes;
    use super::sut::materials::{lookup_cached, pattern_keys};
    use layer_core::{MAX_BRUSH_TIP_IMAGES, MAX_PAPER_IMAGE_EXTENT};
    use layer_ui::brush_library::SET_NAME_LIMIT;

    let big_side = MAX_PAPER_IMAGE_EXTENT + 512;
    let row_bytes = (big_side as usize).div_ceil(8);
    let pat_1bit = PsdPattern {
        mode: 0, width: big_side, height: big_side, name: "Huge1Bit".into(), id: "p1".into(),
        palette: None, depth: 1, channels: vec![vec![0xAA; row_bytes * big_side as usize]], alpha: None,
    };
    let (dw, dh, px) = pattern_to_gray(&pat_1bit).expect("1-bit pattern");
    assert_eq!((dw, dh), (MAX_PAPER_IMAGE_EXTENT, MAX_PAPER_IMAGE_EXTENT));
    assert_eq!(px.len(), (dw as usize) * (dh as usize));
    assert!(px.contains(&255) && px.contains(&0));

    let s16 = AbrSample { id: "s16".into(), width: 2, height: 1, depth: 16, data: vec![0xFF, 0xFF, 0x00, 0x00] };
    assert_eq!(sample_to_u8(&s16, false, false), vec![255, 0]);
    assert_eq!(sample_to_u8(&s16, true, false), vec![0, 255]);

    let wide_sql = "CREATE TABLE Wide(a INTEGER, b TEXT, c1 TEXT, c2 TEXT, c3 TEXT, c4 TEXT, c5 TEXT, c6 TEXT, c7 TEXT, c8 TEXT)";
    let wide_db = test_database(&[("Wide", wide_sql, vec![vec![SqlValue::Int(7), SqlValue::Text("ok".into())]])]);
    let db = sqlite::open(&wide_db).unwrap();
    let tbl = db.table("Wide").unwrap();
    assert_eq!(tbl.rows[0].len(), 2);
    assert_eq!(tbl.col("c8"), Some(9));
    assert!(tbl.get(&tbl.rows[0], "c8").is_none());

    let null_rows: Vec<Vec<SqlValue>> = (0..50).map(|_| vec![SqlValue::Null; 200]).collect();
    let null_db = test_database(&[("Nulls", "CREATE TABLE Nulls(a INTEGER)", null_rows)]);
    let parsed_nulls = sqlite::open(&null_db).unwrap().table("Nulls").unwrap();
    let total_vals: usize = parsed_nulls.rows.iter().map(Vec::len).sum();
    assert!(total_vals * size_of::<SqlValue>() <= null_db.len());
    assert!(parsed_nulls.rows.len() < 50);

    let page2 = 16384;
    let mut ovf_db = test_database(&[("Ovf", "CREATE TABLE Ovf(a BLOB)", vec![vec![SqlValue::Blob(vec![0u8; 20_000])]])]);
    let ovf_cell = u16::from_be_bytes([ovf_db[page2 + 8], ovf_db[page2 + 9]]) as usize;
    let mut pos = page2 + ovf_cell;
    for _ in 0..2 {
        while ovf_db[pos] & 0x80 != 0 { pos += 1; }
        pos += 1;
    }
    ovf_db[pos..pos + 2].copy_from_slice(&[0x02, 0x00]);
    let dup_cells = 50u16;
    ovf_db[page2 + 3..page2 + 5].copy_from_slice(&dup_cells.to_be_bytes());
    for i in 0..usize::from(dup_cells) {
        ovf_db[page2 + 8 + 2 * i..page2 + 10 + 2 * i].copy_from_slice(&(ovf_cell as u16).to_be_bytes());
    }
    let ovf_tbl = sqlite::open(&ovf_db).unwrap().table("Ovf").unwrap();
    assert!(ovf_tbl.rows.len() * 20_000 <= ovf_db.len());
    assert!(ovf_tbl.rows.len() < usize::from(dup_cells));

    let bad_hdr_cases: &[&[u8]] = &[
        &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFC, 0x06],
        &[0x8F, 0xFF, 0xFF, 0xFF, 0x7C, 0x06, 0x00, 0x00, 0x00, 0x00],
        &[0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    ];
    for patch in bad_hdr_cases {
        let mut bad_hdr = test_database(&[("T", "CREATE TABLE T(a INTEGER)", vec![vec![SqlValue::Int(1)]])]);
        let cell_off = u16::from_be_bytes([bad_hdr[page2 + 8], bad_hdr[page2 + 9]]) as usize;
        let payload_off = page2 + cell_off + 2;
        bad_hdr[payload_off..payload_off + patch.len()].copy_from_slice(patch);
        let bad_tbl = sqlite::open(&bad_hdr).unwrap().table("T").unwrap();
        assert!(bad_tbl.rows.is_empty());
    }

    let cancel = AtomicBool::new(false);
    let long_folder = "F".repeat(SET_NAME_LIMIT + 100);
    let root_u = vec![1u8; 16];
    let folder_u = vec![2u8; 16];
    let brush_u = vec![3u8; 16];
    let sut_db = test_database(&[
        ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlValue::Blob(root_u.clone())]]),
        ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeFirstChildUuid BLOB, NodeNextUuid BLOB, NodeVariantID INTEGER)", vec![
            vec![SqlValue::Blob(root_u), SqlValue::Text("Root".into()), SqlValue::Blob(folder_u.clone()), SqlValue::Null, SqlValue::Int(0)],
            vec![SqlValue::Blob(folder_u), SqlValue::Text(long_folder), SqlValue::Blob(brush_u.clone()), SqlValue::Null, SqlValue::Int(0)],
            vec![SqlValue::Blob(brush_u), SqlValue::Text("FirstWins".into()), SqlValue::Null, SqlValue::Null, SqlValue::Int(7)],
        ]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", vec![
            vec![SqlValue::Int(7), SqlValue::Real(18.0)],
            vec![SqlValue::Int(7), SqlValue::Real(99.0)],
        ]),
    ]);
    let parsed_sut_db = sqlite::open(&sut_db).unwrap();
    let nodes_tbl = parsed_sut_db.table("Node").unwrap();
    let ordered = collect_ordered_nodes(&parsed_sut_db, &nodes_tbl);
    let brush_path = ordered.iter().find(|(idx, _)| *idx == 2).map(|(_, p)| p).expect("brush node");
    assert_eq!(brush_path.len(), 1);
    assert_eq!(brush_path[0].chars().count(), SET_NAME_LIMIT);
    let sut = read_sut(&sut_db, "dup.sutg", Some(300.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(sut.manifest.brushes.len(), 1);
    assert_eq!(sut.manifest.brushes[0].settings.get("size"), Some(&18.0));
    assert_eq!(sut.manifest.sets[0].name.chars().count(), SET_NAME_LIMIT);

    let mut fallback_blob = Vec::new();
    let push_utf16 = |dst: &mut Vec<u8>, s: &str| {
        for u in s.encode_utf16() { dst.extend_from_slice(&u.to_le_bytes()); }
        dst.extend_from_slice(&0u16.to_le_bytes());
    };
    push_utf16(&mut fallback_blob, &format!("tool:data:{}", "x".repeat(2000)));
    for i in 0..(MAX_BRUSH_TIP_IMAGES + 10) {
        let k = format!("m:data:key{i:02}");
        push_utf16(&mut fallback_blob, &k);
        push_utf16(&mut fallback_blob, &k);
    }
    let keys = pattern_keys(&fallback_blob);
    assert_eq!(keys.len(), MAX_BRUSH_TIP_IMAGES);
    assert!(keys.iter().all(|k| k.len() < 64));

    let mut cache: std::collections::HashMap<String, Option<u32>> = std::collections::HashMap::new();
    let mut loads = 0usize;
    for _ in 0..5 {
        let r: Result<Option<&u32>, ()> = lookup_cached(&mut cache, "missing:data:1", || { loads += 1; Ok(None) });
        assert!(r.unwrap().is_none());
    }
    assert_eq!(loads, 1);
    assert!(cache.contains_key("missing:data:1"));
    for _ in 0..5 {
        let r: Result<Option<&u32>, ()> = lookup_cached(&mut cache, "present:data:2", || { loads += 1; Ok(Some(42)) });
        assert_eq!(r.unwrap(), Some(&42));
    }
    assert_eq!(loads, 2);

    assert!(!looks_like_abr(&[0, 1, 0, 2, 0, 99, 0xFF, 0xFF, 0xFF, 0xF8]));
}

#[test]
fn abr_mixer_and_sut_watercolor_map_onto_stamp_wet_mix() {
    use layer_core::ColorMixSpace;
    let cancel = AtomicBool::new(false);

    let tool_opts = Descriptor::new("toolOptions")
        .with("wet", unit_f(b"#Prc", 45.0))
        .with("load", unit_f(b"#Prc", 70.0))
        .with("mix", unit_f(b"#Prc", 60.0))
        .with("wtVr", brvr(0, 35.0, 0.0));
    let tip = Descriptor::new("computedBrush")
        .with("Dmtr", unit_f(b"#Pxl", 48.0))
        .with("Hrdn", unit_f(b"#Prc", 80.0))
        .with("Spcn", unit_f(b"#Prc", 12.0));
    let preset = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Mixer Round"))
        .with("Brsh", Value::Descriptor(tip.clone()))
        .with("Wtdg", Value::Boolean(true))
        .with("toolOptions", Value::Descriptor(tool_opts));
    let dry_preset = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Dry Round"))
        .with("Brsh", Value::Descriptor(tip.clone()));
    let abr = write_v6_folders(2, &[], &[], &[preset, dry_preset], &[vec![], vec![]], true).unwrap();
    let imported = read_abr(&abr, "mixer.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let b = &imported.manifest.brushes[0];
    assert_eq!(b.settings.get("dilution"), Some(&0.45));
    assert_eq!(b.settings.get("charge"), Some(&0.70));
    assert_eq!(b.settings.get("pull"), Some(&0.60));
    assert_eq!(b.settings.get("wetness_jitter"), Some(&0.35));
    assert_eq!(b.settings.get("color_mixing"), Some(&(ColorMixSpace::Classic as u8 as f32)));
    assert_eq!(imported.manifest.brushes[1].settings.get("color_mixing"), None);
    let edges: Vec<_> = imported.manifest.brushes.iter().map(|b| b.to_snapshot().unwrap()).map(|b| (b.rendering.wet_edge, b.opacity)).collect();
    assert_eq!(edges, [(0.2, 0.6), (0.0, 1.0)]);
    assert!(imported.notes.contains(&BrushImportNote::AbrWetEdgesApproximate));
    assert!(!imported.notes.contains(&BrushImportNote::AbrTipNoiseLeftOff));

    let u_root = vec![1, 1, 1, 1];
    let u_b1 = vec![2, 2, 2, 2];
    let u_b2 = vec![3, 3, 3, 3];
    let u_b3 = vec![4, 4, 4, 4];
    let sut_db = test_database(&[
        ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlValue::Blob(u_root.clone())]]),
        ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)", vec![
            vec![SqlValue::Blob(u_root), SqlValue::Text("Root".into()), SqlValue::Int(0), SqlValue::Blob(u_b1.clone()), SqlValue::Blob(vec![0])],
            vec![SqlValue::Blob(u_b1), SqlValue::Text("Running Oil".into()), SqlValue::Int(1), SqlValue::Blob(vec![0]), SqlValue::Blob(u_b2.clone())],
            vec![SqlValue::Blob(u_b2), SqlValue::Text("Standard Oil".into()), SqlValue::Int(2), SqlValue::Blob(vec![0]), SqlValue::Blob(u_b3.clone())],
            vec![SqlValue::Blob(u_b3), SqlValue::Text("Pigment Oil".into()), SqlValue::Int(3), SqlValue::Blob(vec![0]), SqlValue::Blob(vec![0])],
        ]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseWaterColor INTEGER, BrushMixColor REAL, BrushMixColorExtension REAL, BrushWaterColor INTEGER, BrushBlur REAL, BrushColorMixingMode INTEGER, BrushLmsLinearity REAL)", vec![
            vec![SqlValue::Int(1), SqlValue::Real(64.0), SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(75.0), SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(1), SqlValue::Real(0.0)],
            vec![SqlValue::Int(2), SqlValue::Real(64.0), SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(75.0), SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(0), SqlValue::Real(0.0)],
            vec![SqlValue::Int(3), SqlValue::Real(64.0), SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(75.0), SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(0), SqlValue::Real(0.5)],
        ]),
    ]);
    let sut = read_sut(&sut_db, "oil.sut", Some(300.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let sb = &sut.manifest.brushes[0];
    assert_eq!(sut.imported.pack.brushes[0].painted().unwrap().stabilization.strength, 0.0);
    let mix = sb.to_snapshot().unwrap().wet_mix;
    assert_eq!((mix.average, sb.settings["overlap"]), (1.0, layer_core::BrushAccumulation::Flow as u8 as f32));
    assert!((sb.settings["blur"] - 0.30).abs() < 1e-5);
    assert_eq!(sb.settings.get("color_mixing"), Some(&(ColorMixSpace::Paint as u8 as f32)));
    assert_eq!(sut.manifest.brushes[1].settings.get("color_mixing"), Some(&(ColorMixSpace::Classic as u8 as f32)));
    assert_eq!(sut.manifest.brushes[2].settings.get("color_mixing"), Some(&(ColorMixSpace::Paint as u8 as f32)));

    assert_eq!(classify_prefix(&sut_db, "oil.sut"), PrefixClass::BrushArchive);
    assert_eq!(classify_prefix(&sut_db, "misnamed.clip"), PrefixClass::BrushArchive);
    assert_eq!(sqlite_schema_prefix_len(&sut_db[..256]), Some(16_384));
    assert_eq!(detect_brush_format(b"CSFCHUNK\0\0\0\0\0\0\0\0", "painting.clip"), None);
    assert_eq!(detect_brush_format(b"CSFCHUNK\0\0\0\0\0\0\0\0", "misnamed.sut"), None);
    assert_eq!(classify_prefix(b"CSFCHUNK\0\0\0\0\0\0\0\0", "misnamed.sut"), PrefixClass::LayeredDrawing);
    assert_eq!(classify_prefix(b"CSFCHUNK\0\0\0\0\0\0\0\0", "misnamed.png"), PrefixClass::LayeredDrawing);
}

#[test]
fn clip_studio_mixing_keeps_the_density_and_the_amount_of_paint_apart() {
    let mixing = |amount, density, stretch, spacing| {
        let bare = sut::mixing::TipPrint::round(1.0).bare_canvas(spacing, 0.0, stretch);
        let values = sut::mixing::paint_mixing(amount, density, stretch, spacing, bare).map(|(_, value)| value);
        assert!(values.iter().all(|value| (-1.0..=1.0).contains(value)), "{values:?}");
        values
    };
    for spacing in [0.02, 0.1, 0.4, 1.2] {
        assert_eq!(mixing(1.0, 1.0, 0.0, spacing), [1.0, 0.0, 0.0, 1.0, 1.0], "plain paint at {spacing}");
        assert_eq!(mixing(0.0, 0.0, 1.0, spacing)[0], 0.0, "a blender brings no paint at {spacing}");
        for density in [0.25, 0.5, 0.75, 1.0] {
            let [charge, dilution, pull, less, _] = mixing(0.25, density, 0.9, spacing);
            let more = mixing(0.75, density, 0.9, spacing);
            assert_eq!([charge, dilution, pull], more[..3], "the amount of paint only matters over paint");
            assert!(less < more[3], "more paint covers more: {less} and {}", more[3]);
            let kept = |[charge, dilution, pull, ..]: [f32; 5]| (1.0 - charge * (1.0 - dilution) * (1.0 - 0.8 * pull)) * pull;
            assert!(kept(more) > kept(mixing(0.75, density, 0.1, spacing)), "a longer stretch keeps more");
            if dilution > 0.0 && charge < 1.0 {
                assert!((charge * (1.0 - 0.75 * dilution) - density).abs() < 1e-5, "the first touch has the density");
            }
        }
    }
}

#[test]
fn clip_studio_mixing_settles_as_opaque_as_in_clip_studio() {
    let settled = |tip: &sut::mixing::TipPrint, density: f32, stretch: f32, spacing: f32| {
        let bare = tip.bare_canvas(spacing, 0.0, stretch);
        let [charge, dilution, pull, ..] = sut::mixing::paint_mixing(0.5, density, stretch, spacing, bare).map(|(_, value)| value);
        let fresh = charge * (1.0 - dilution) * (1.0 - 0.8 * pull);
        let picked_up = (1.0 - fresh) * (1.0 - pull) * bare.weighted;
        fresh / (fresh + picked_up)
    };
    let close = |got: f32, measured: f32| assert!((got - measured).abs() < 0.06, "{got} against {measured} in Clip Studio");
    for (hardness, density, spacing, measured) in [
        (1.0, 0.75, 0.1, 0.949), (1.0, 0.5, 0.1, 0.863), (1.0, 0.25, 0.1, 0.675), (0.3, 0.5, 0.1, 0.694),
        (1.0, 0.5, 0.02, 0.941), (1.0, 0.5, 0.05, 0.910), (1.0, 0.5, 0.2, 0.780), (1.0, 0.5, 0.4, 0.659),
    ] {
        for stretch in [0.0, 0.25] { close(settled(&sut::mixing::TipPrint::round(hardness), density, stretch, spacing), measured); }
    }
    let hairs: Vec<u8> = (0..48 * 16).map(|at| if at / 16 % 4 == 0 { 230 } else { 20 }).collect();
    let hairs = sut::mixing::TipPrint::of_image(16, 48, &hairs);
    for spacing in [0.02, 0.03, 0.1] {
        let bare = hairs.bare_canvas(spacing, 0.0, 0.25).whole_footprint;
        close(settled(&hairs, 0.33, 0.25, spacing), 0.33 / (0.33 + 0.67 * bare));
        assert!(settled(&hairs, 0.33, 0.25, spacing) < 0.75, "faint hairs pick up the bare canvas between them");
    }
}

#[test]
fn definite_images_beat_brush_suffix_while_positive_brush_and_workspace_signatures_win() {
    let bmp = b"BM\x46\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x02\0\0\0";
    let images: &[(&str, &[u8])] = &[
        ("png", b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"),
        ("jpeg", b"\xFF\xD8\xFF\xE0\x00\x10JFIF"),
        ("webp", b"RIFF\x24\x00\x00\x00WEBPVP8 "),
        ("tiff-le", b"II*\x00\x08\x00\x00\x00"),
        ("tiff-be", b"MM\x00*\x00\x00\x00\x08"),
        ("bigtiff-le", b"II+\x00\x08\x00\x00\x00"),
        ("bigtiff-be", b"MM\x00+\x00\x08\x00\x00"),
        ("orf-mmor", b"MMOR\x00\x00\x00\x08"),
        ("cr3", b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01"),
        ("raf", b"FUJIFILMCCD-RAW 0201"),
        ("gif", b"GIF89a\x01\x00\x01\x00"),
        ("bmp", bmp),
        ("exr", b"\x76\x2F\x31\x01\x02\x00\x00\x00"),
        ("avif-compat", b"\x00\x00\x00\x18ftypmiaf\x00\x00\x00\x00miafavif"),
        ("heic", b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic"),
    ];
    for (label, bytes) in images {
        for ext in ["abr", "brushset", "brush", "sut", "sutg", "capybrushes", "bin"] {
            let name = format!("renamed.{ext}");
            assert_eq!(detect_brush_format(bytes, &name), None, "{label} as {name}");
            assert_eq!(classify_prefix(bytes, &name), PrefixClass::Image, "{label} as {name}");
        }
    }

    let abr = b"\x00\x06\x00\x018BIMsamp\x00\x00\x00\x00";
    let ws = br#"{"format":"capycanvas-workspace","version":3,"kind":"workspace_backup"}"#;
    let tb = br#"{"format":"capycanvas-workspace","version":3,"kind":"toolbar"}"#;
    assert_eq!(classify_prefix(abr, "photo.png"), PrefixClass::BrushArchive);
    assert_eq!(classify_prefix(ws, "photo.png"), PrefixClass::WorkspacePackage(WorkspaceFileKind::WorkspaceBackup));
    assert_eq!(classify_prefix(tb, "photo.jpg"), PrefixClass::WorkspacePackage(WorkspaceFileKind::Toolbar));
    assert_eq!(classify_prefix(b"not a valid brush", "broken.abr"), PrefixClass::BrushArchive);

    for (label, bytes, name) in [
        ("mp4", b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41".as_slice(), "video.mp4"),
        ("mov", b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00qt  ", "clip.mov"),
        ("wav", b"RIFF\x24\x00\x00\x00WAVEfmt ", "audio.wav"),
        ("raw-dib", b"\x28\x00\x00\x00\x02\x00\x00\x00\x02\x00\x00\x00", "raw.bin"),
        ("bm-text", b"BMO notes for sketch", "notes.txt"),
    ] {
        assert_eq!(classify_prefix(bytes, name), PrefixClass::Other, "{label}");
    }
    assert_eq!(classify_prefix(b"\xFF\x0A\x00\x00\x00\x00\x00\x00", "next.jxl"), PrefixClass::Image);
    assert_eq!(classify_prefix(b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A", "next.abr"), PrefixClass::Image);
}

#[test]
fn brush_import_notes_and_refusals_localize() {
    use layer_ui::{Localizer, UiLanguage};

    let cancel = AtomicBool::new(false);
    let preset = Descriptor::new("brushPreset")
        .with("Nm  ", txt("Dual"))
        .with(
            "Brsh",
            Value::Descriptor(
                Descriptor::new("computedBrush")
                    .with("Dmtr", unit_f(b"#Pxl", 32.0))
                    .with("Hrdn", unit_f(b"#Prc", 80.0)),
            ),
        )
        .with(
            "dualBrush",
            Value::Descriptor(
                Descriptor::new("dualBrush").with("useDualBrush", Value::Boolean(true)),
            ),
        );
    let mut damaged_abr = write_v6_folders(2, &[], &[], &[preset], &[vec![]], true).unwrap();
    damaged_abr.extend_from_slice(b"8BIMsamp\x00\x00\x00\x10\xFF\xFF");

    let parsed = read_brush_file(
        &mut Cursor::new(&damaged_abr),
        "damaged.abr",
        None,
        &mut BrushJobBudget::for_process(),
        &cancel,
    )
    .unwrap();
    assert!(parsed.notes.contains(&BrushImportNote::AbrDamagedSections {
        file: "damaged.abr".into(),
    }));
    assert!(parsed.notes.contains(&BrushImportNote::SecondBrushMissing { brush: "Dual".into() }));

    let refused = read_brush_file(
        &mut Cursor::new(b"\x00\x06\x00\x028BIMdesc\x00\x00\x00\x04\x00\x00"),
        "broken.abr",
        None,
        &mut BrushJobBudget::for_process(),
        &cancel,
    )
    .unwrap_err();

    let en = Localizer::shared(UiLanguage::English);
    let ja = Localizer::shared(UiLanguage::Japanese);
    let ja_notes: Vec<String> = parsed.notes.iter().map(|n| n.message(&ja)).collect();
    let en_notes: Vec<String> = parsed.notes.iter().map(|n| n.message(&en)).collect();
    for (rendered, english) in ja_notes.iter().zip(&en_notes) {
        assert_ne!(rendered, english, "import note stayed raw English");
    }
    assert_ne!(refused.message(&ja), refused.message(&en));

    let all_notes = [
        BrushImportNote::TipsScaledDown,
        BrushImportNote::SecondBrushSettingsLeftOff { settings: vec![layer_core::recipe::table::MainOnly::Depth] },
        BrushImportNote::SecondBrushOlderNormal,
        BrushImportNote::SecondBrushUnknownJoin { brush: "A".into(), join: "3".into() },
        BrushImportNote::SecondBrushMissing { brush: "A".into() },
        BrushImportNote::AbrDamagedSections { file: "a.abr".into() },
        BrushImportNote::AbrUnsupportedDynamics,
        BrushImportNote::AbrBristleTipsRound,
        BrushImportNote::AbrColorPurityLeftOff,
        BrushImportNote::AbrWetEdgesApproximate,
        BrushImportNote::AbrTipNoiseLeftOff,
        BrushImportNote::AbrUnsupportedBlendMode,
        BrushImportNote::AbrMissingTips { count: 1 },
        BrushImportNote::AbrMissingTips { count: 3 },
        BrushImportNote::AbrMissingTextures { count: 1 },
        BrushImportNote::AbrMissingTextures { count: 2 },
        BrushImportNote::SutSkippedNonBrushes { count: 1 },
        BrushImportNote::SutSkippedNonBrushes { count: 4 },
        BrushImportNote::SutMissingMaterials,
        BrushImportNote::SutPhysicalSizeDefaultPpi,
        BrushImportNote::SutPreviewTips,
        BrushImportNote::SutWatercolorEdgesLeftOff,
        BrushImportNote::SutPixelEdgesLeftOff,
        BrushImportNote::SutDualBrushLeftOut,
        BrushImportNote::SutRibbonColorLeftOff,
        BrushImportNote::ProcreateDamagedBrushes { count: 1 },
        BrushImportNote::ProcreateDamagedBrushes { count: 3 },
        BrushImportNote::ProcreateUnsupportedVersions { count: 1 },
        BrushImportNote::ProcreateUnsupportedVersions { count: 2 },
        BrushImportNote::ProcreateStockAssetsReplaced,
        BrushImportNote::ProcreateDamagedImages,
        BrushImportNote::ProcreateMaterialsLeftOut,
        BrushImportNote::ProcreateWetMixApproximate,
        BrushImportNote::ProcreateEdgesApproximate,
        BrushImportNote::ProcreateGrainsCapped,
        BrushImportNote::ProcreateMemoryBudgetPartial { count: 1 },
        BrushImportNote::ProcreateMemoryBudgetPartial { count: 4 },
    ];
    for note in &all_notes {
        let ja_text = note.message(&ja);
        let en_text = note.message(&en);
        assert!(!ja_text.is_empty());
        assert_ne!(ja_text, en_text, "note {note:?} stayed English in Japanese");
    }
    let all_refusals = [
        BrushImportRefusal::Unreadable,
        BrushImportRefusal::Cancelled,
        BrushImportRefusal::MemoryBudget,
        BrushImportRefusal::TooManyFiles,
        BrushImportRefusal::TooManyBrushes,
        BrushImportRefusal::TooManyAssets,
        BrushImportRefusal::UnsupportedVersion,
        BrushImportRefusal::DamagedFile,
        BrushImportRefusal::MissingAsset,
        BrushImportRefusal::InvalidImage,
        BrushImportRefusal::NoImportableBrushes,
        BrushImportRefusal::ExportNoBrushes,
    ];
    for refusal in all_refusals {
        let ja_text = refusal.message(&ja);
        let en_text = refusal.message(&en);
        assert!(!ja_text.is_empty());
        assert_ne!(ja_text, en_text, "refusal {refusal:?} stayed English in Japanese");
    }
}

fn build_zip(entries: &[(&str, &[u8], u16, u64)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();
    for &(name, data, method, uncomp) in entries {
        let off = out.len() as u32;
        let crc = if method == 0 { layer_core::package::archive::crc32(data) } else { 0 };
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(uncomp as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        cd.extend_from_slice(&0x02014b50u32.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(uncomp as u32).to_le_bytes());
        cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&off.to_le_bytes());
        cd.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    let cd_len = cd.len() as u32;
    out.extend_from_slice(&cd);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn deflate_zeros_stream(len: usize) -> Vec<u8> {
    let mut bits = 0u64;
    let mut nbits = 0u32;
    let mut out = Vec::new();
    let mut push = |val: u32, count: u32| {
        bits |= u64::from(val) << nbits;
        nbits += count;
        while nbits >= 8 {
            out.push((bits & 0xFF) as u8);
            bits >>= 8;
            nbits -= 8;
        }
    };
    let push_rev = |val: u32, count: u32, push: &mut dyn FnMut(u32, u32)| {
        let mut r = 0u32;
        for i in 0..count {
            if (val & (1 << (count - 1 - i))) != 0 {
                r |= 1 << i;
            }
        }
        push(r, count);
    };
    push(1, 1);
    push(1, 2);
    if len > 0 {
        push_rev(0x30, 8, &mut push);
        let mut rem = len - 1;
        while rem >= 258 {
            push_rev(0xC5, 8, &mut push);
            push_rev(0, 5, &mut push);
            rem -= 258;
        }
        for _ in 0..rem {
            push_rev(0x30, 8, &mut push);
        }
    }
    push_rev(0, 7, &mut push);
    if nbits > 0 {
        out.push((bits & 0xFF) as u8);
    }
    out
}

fn build_procreate_archive(
    fields: impl FnOnce(&mut super::plist::writer::ArchiveBuilder) -> Vec<(&'static str, super::plist::Value)>,
    version: i64,
) -> Vec<u8> {
    let mut b = super::plist::writer::ArchiveBuilder::new();
    let entries = fields(&mut b);
    let root = b.object(&["SilicaBrush", "NSObject"], entries);
    b.finish_version(root, version)
}

#[test]
fn procreate_brush_and_brushset_map_wet_mix_curves_taper_stock_and_embedded_tips_and_grains() {
    use super::plist::Value as PVal;
    use layer_core::{BRISTLE_LINES_TIP_ASSET, BrushAccumulation, paper::paper_asset_id};
    let cancel = AtomicBool::new(false);

    let shape_pixels: Vec<u8> = (0..16 * 16).map(|i| if i % 2 == 0 { 220 } else { 40 }).collect();
    let shape_png = layer_core::tip_masks::encode_tip_png(16, 16, &shape_pixels).unwrap();
    let grain_pixels: Vec<u8> = (0..8 * 8).map(|i| ((i * 17) % 256) as u8).collect();
    let grain_png = layer_core::tip_masks::encode_tip_png(8, 8, &grain_pixels).unwrap();

    let wet_archive = build_procreate_archive(|b| {
        let name = b.string("Oil Mix");
        let author = b.string("Atelier Pro");
        let p0 = b.string("{0.0, 0.0}");
        let p1 = b.string("{0.4, 0.8}");
        let p2 = b.string("{1.0, 1.0}");
        let pts = b.array(vec![p0, p1, p2]);
        let curve = b.object(&["SilicaCurve", "NSObject"], vec![("points", pts)]);
        vec![
            ("name", name),
            ("authorName", author),
            ("maxSize", PVal::Real(1.0)),
            ("paintSize", PVal::Real(0.25)),
            ("paintOpacity", PVal::Real(0.9)),
            ("dynamicsGlazedFlow", PVal::Real(0.75)),
            ("plotSpacing", PVal::Real(0.18)),
            ("plotJitter", PVal::Real(0.4)),
            ("shapeInverted", PVal::Bool(true)),
            ("shapeRoundness", PVal::Real(0.65)),
            ("shapeOrientation", PVal::Int(3)),
            ("shapeAngle", PVal::Real(0.2)),
            ("shapeFlipXJitter", PVal::Bool(true)),
            ("shapeAzimuth", PVal::Bool(true)),
            ("extendedBlend2", PVal::Int(18)),
            ("renderingRecursiveMixing", PVal::Bool(true)),
            ("renderingModulatedTransfer", PVal::Bool(true)),
            ("alphaThreshold", PVal::Bool(true)),
            ("alphaThresholdAmount", PVal::Real(0.35)),
            ("dynamicsMix", PVal::Real(0.55)),
            ("dynamicsLoad", PVal::Real(0.8)),
            ("dynamicsPressureMix", PVal::Real(0.6)),
            ("dynamicsWetAccumulation", PVal::Real(0.7)),
            ("dynamicsMixSoftening", PVal::Real(0.25)),
            ("dynamicsBlur", PVal::Real(0.3)),
            ("dynamicsWetnessJitter", PVal::Real(0.15)),
            ("dynamicsPressureSize", PVal::Real(0.85)),
            ("dynamicsPressureOverall", curve),
            ("dynamicsJitterHue", PVal::Real(0.12)),
            ("pencilTaperStartLength", PVal::Real(0.2)),
            ("pencilTaperEndLength", PVal::Real(0.3)),
            ("pencilTaperSize", PVal::Real(0.8)),
            ("textureApplication", PVal::Int(1)),
            ("textureScale", PVal::Real(2.0)),
            ("grainDepth", PVal::Real(0.7)),
            ("textureInverted", PVal::Bool(true)),
            ("grainBlendModeExtended", PVal::Int(30)),
            ("wetEdgesAmount", PVal::Real(0.4)),
        ]
    }, 100_000);

    let stock_archive = build_procreate_archive(|b| {
        let name = b.string("Bristle Stand-In");
        let shape = b.string("Stock/Bristle-Fan.png");
        let grain = b.string("Stock/Canvas-Rough.png");
        vec![
            ("name", name),
            ("bundledShapePath", shape),
            ("bundledGrainPath", grain),
            ("dynamicsGlaze", PVal::Bool(true)),
            ("dynamicsMix", PVal::Real(0.9)),
            ("extendedBlend2", PVal::Int(34)),
            ("maxSize", PVal::Real(0.5)),
            ("metallicAmount", PVal::Real(0.5)),
        ]
    }, 100_000);

    let xml_plist = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\
<plist version=\"1.0\"><dict>\
<key>name</key><string>Studio &amp; Oils</string>\
<key>brushes</key><array><string>folder-b</string><string>folder-a</string></array>\
</dict></plist>";

    let big_thumb = vec![0xABu8; 16 * 1024];
    let brushset = build_zip(&[
        ("QuickLook/Thumbnail.png", &big_thumb, 0, big_thumb.len() as u64),
        ("brushset.plist", xml_plist, 0, xml_plist.len() as u64),
        ("folder-a/Brush.archive", &wet_archive, 0, wet_archive.len() as u64),
        ("folder-a/Shape.png", &shape_png, 0, shape_png.len() as u64),
        ("folder-a/Grain.png", &grain_png, 0, grain_png.len() as u64),
        ("folder-a/Sub01/Brush.archive", &stock_archive, 0, stock_archive.len() as u64),
        ("folder-a/Engine/Key.txt", b"custom.engine", 0, 13),
        ("folder-b/Brush.archive", &stock_archive, 0, stock_archive.len() as u64),
    ]);

    assert_eq!(detect_brush_format(&brushset[..8192], "oils.brushset"), Some(BrushFileFormat::Procreate));
    assert_eq!(classify_prefix(&brushset[..8192], "oils.brushset"), PrefixClass::BrushArchive);
    assert!(is_procreate_zip(&mut Cursor::new(&brushset)));

    assert_eq!(read_brush_file(&mut Cursor::new(&brushset), "renamed.zip", None, &mut BrushJobBudget::for_process(), &cancel).unwrap().pack.brushes.len(), 2);
    let res = read_procreate(&mut Cursor::new(&brushset), "renamed.zip", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(res.manifest.name.as_deref(), Some("Studio & Oils"));
    assert_eq!(res.manifest.sets.len(), 1);
    assert_eq!(res.manifest.sets[0].name, "Studio & Oils");
    assert_eq!(res.manifest.brushes.len(), 2);
    assert_eq!(res.manifest.brushes[0].name, "Bristle Stand-In");
    assert_eq!(res.manifest.brushes[1].name, "Oil Mix");

    let sb = &res.manifest.brushes[0];
    assert_eq!(sb.tip, Some(SavedBrushTip::image(BRISTLE_LINES_TIP_ASSET.into())));
    assert_eq!(sb.texture, Some(SavedBrushTexture::image(paper_asset_id("canvas"))));
    assert_eq!(sb.settings.get("dilution"), None);
    assert_eq!(sb.settings.get("color_mixing"), None);
    assert_eq!(sb.settings.get("blend_mode"), Some(&(BrushBlendMode::Darken as u8 as f32)));
    assert_eq!(sb.settings.get("overlap"), Some(&(BrushAccumulation::Flow as u8 as f32)));

    let wb = &res.manifest.brushes[1];
    assert!((wb.settings["size"] - 64.75).abs() < 1e-3);
    assert_eq!(wb.settings.get("dilution"), Some(&0.55));
    assert_eq!(["charge", "attack", "charge_depletion"].map(|key| wb.settings.get(key)), [None; 3]);
    assert_eq!(wb.settings.get("pull"), Some(&0.7));
    assert_eq!(wb.settings.get("blur"), Some(&0.3));
    assert_eq!(wb.settings.get("wetness_jitter"), Some(&0.15));
    assert_eq!(wb.settings.get("color_mixing"), Some(&(layer_core::ColorMixSpace::Classic as u8 as f32)));
    assert_eq!(wb.settings.get("blend_mode"), Some(&(BrushBlendMode::Behind as u8 as f32)));
    assert_eq!(wb.settings.get("overlap"), Some(&(BrushAccumulation::Gradual as u8 as f32)));
    assert_eq!(wb.settings.get("alpha_threshold"), Some(&0.35));
    assert_eq!(wb.settings.get("alpha_cutoff_mode"), Some(&1.0));
    assert_eq!(wb.settings.get("wet_edge"), Some(&0.4));
    assert_eq!(wb.settings.get("grain_placement"), Some(&(GrainPlacement::PerStroke as u8 as f32)));
    assert_eq!(wb.settings.get("grain_mode"), Some(&(GrainBlendMode::Normal as u8 as f32)));
    let Some(SavedBrushTexture::Image { asset: tex_asset, .. }) = &wb.texture else { panic!("embedded grain expected") };
    let tex_id = layer_core::paper::paper_id_from_asset(tex_asset).unwrap();
    let tex_img = stored_paper(tex_id, &res.assets[&(BrushAssetKind::Texture, tex_id.to_string())]).unwrap();
    let mut tex_row = vec![0; tex_img.row_bytes()];
    tex_img.rows().read(0, &mut tex_row).unwrap();
    assert_eq!((tex_row[0], tex_row[255]), (255, 255 - 119));
    assert_eq!(wb.settings.get("taper"), Some(&(TaperMode::Off as u8 as f32)));
    let wb_opts = wb.options.as_ref().unwrap();
    assert_eq!(wb_opts.pen_taper, Some([0.2, 0.3, 0.8, 0.0, 0.0]));
    assert_eq!(wb_opts.taper_clock, Some(layer_core::TaperClock::Timed));
    assert!(wb.to_snapshot().unwrap().natural_curves.as_ref().unwrap().table(layer_core::ResponseChannel::PressureOverall).is_some());
    assert_eq!(wb.meta.as_ref().and_then(|m| m.maker.as_deref()), Some("Atelier Pro"));
    let Some(SavedBrushTip::Image { asset: tip_asset, .. }) = &wb.tip else { panic!("embedded tip expected") };
    let tip_id = tip_id_from_asset(tip_asset).unwrap();
    let (tw, th, decoded_tip) = decode_tip_png(res.assets.get(&(BrushAssetKind::Tip, tip_id.to_string())).unwrap()).unwrap();
    assert_eq!((tw, th), (256, 256));
    assert_eq!(decoded_tip[0], 35);
    assert_eq!(decoded_tip[255], 215);

    assert!(res.notes.contains(&BrushImportNote::ProcreateStockAssetsReplaced));
    assert!(res.notes.contains(&BrushImportNote::SecondBrushUnknownJoin { brush: "Oil Mix".into(), join: "?".into() }));
    assert!(res.notes.contains(&BrushImportNote::ProcreateMaterialsLeftOut));
    assert!(res.notes.contains(&BrushImportNote::ProcreateWetMixApproximate));
    assert!(res.notes.contains(&BrushImportNote::ProcreateEdgesApproximate));

    let single = build_zip(&[("Brush.archive", &stock_archive, 0, stock_archive.len() as u64)]);
    assert_eq!(classify_prefix(&single, "single.zip"), PrefixClass::BrushArchive);
    let one = read_procreate(&mut Cursor::new(&single), "single.brush", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(one.manifest.brushes.len(), 1);
    assert!(one.manifest.sets.is_empty());

    let plain_zip = build_zip(&[("readme.txt", b"hello", 0, 5)]);
    assert!(!is_procreate_zip(&mut Cursor::new(&plain_zip)));
    assert_eq!(classify_prefix(&plain_zip, "plain.zip"), PrefixClass::Other);
}

#[test]
fn procreate_partial_import_hostile_plist_zip_bomb_nested_zip_and_unsupported_version() {
    use super::plist::{ArchiveError, KeyedArchive, Value as PVal, read_plist};
    let cancel = AtomicBool::new(false);

    let ok_a = build_procreate_archive(|b| vec![("name", b.string("Valid A"))], 100_000);
    let ok_b = build_procreate_archive(|b| vec![("name", b.string("Valid B"))], 100_000);
    let future = build_procreate_archive(|b| vec![("name", b.string("Future"))], 200_000);
    let nested_inner = build_zip(&[("Brush.archive", &ok_b, 0, ok_b.len() as u64)]);

    let plist_bin = super::plist::writer::write_plist(&PVal::Dict(std::collections::HashMap::from([
        ("name".into(), PVal::String("Mixed Set".into())),
        ("brushes".into(), PVal::Array(vec![
            PVal::String("a".into()),
            PVal::String("corrupt".into()),
            PVal::String("future".into()),
            PVal::String("b".into()),
            PVal::String("b".into()),
            PVal::String("../escape".into()),
        ])),
    ])));
    let mixed = build_zip(&[
        ("brushset.plist", &plist_bin, 0, plist_bin.len() as u64),
        ("a/Brush.archive", &ok_a, 0, ok_a.len() as u64),
        ("corrupt/Brush.archive", b"bplist00broken", 0, 14),
        ("future/Brush.archive", &future, 0, future.len() as u64),
        ("b/Brush.archive", &ok_b, 0, ok_b.len() as u64),
        ("b/Nested.brush", &nested_inner, 0, nested_inner.len() as u64),
    ]);
    let res = read_procreate(&mut Cursor::new(&mixed), "mixed.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let names: Vec<&str> = res.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["Valid A", "Valid B"]);
    assert!(res.notes.contains(&BrushImportNote::ProcreateDamagedBrushes { count: 1 }));
    assert!(res.notes.contains(&BrushImportNote::ProcreateUnsupportedVersions { count: 1 }));
    assert!(res.notes.len() <= 32);

    let future_only = build_zip(&[("Brush.archive", &future, 0, future.len() as u64)]);
    let err = read_procreate(&mut Cursor::new(&future_only), "future.brush", &mut BrushJobBudget::for_process(), &cancel).unwrap_err();
    assert_eq!(err, BrushImportRefusal::UnsupportedVersion);

    let mut dag = b"bplist00".to_vec();
    let mut offsets = Vec::new();
    let layers = 30usize;
    for i in 0..layers {
        offsets.push(dag.len() as u16);
        dag.extend_from_slice(&[0xA2, (i + 1) as u8, (i + 1) as u8]);
    }
    offsets.push(dag.len() as u16);
    dag.push(0x00);
    let table = dag.len() as u64;
    for off in &offsets { dag.extend_from_slice(&off.to_be_bytes()); }
    dag.extend_from_slice(&[0; 6]);
    dag.extend_from_slice(&[2, 1]);
    dag.extend_from_slice(&(offsets.len() as u64).to_be_bytes());
    dag.extend_from_slice(&0u64.to_be_bytes());
    dag.extend_from_slice(&table.to_be_bytes());
    assert_eq!(read_plist(&dag, 4 << 20), Err(ArchiveError::LimitExceeded));

    let mut cycle = b"bplist00".to_vec();
    cycle.extend_from_slice(&[0xA1, 0x00]);
    let ctable = cycle.len() as u64;
    cycle.push(8);
    cycle.extend_from_slice(&[0; 6]);
    cycle.extend_from_slice(&[1, 1]);
    cycle.extend_from_slice(&1u64.to_be_bytes());
    cycle.extend_from_slice(&0u64.to_be_bytes());
    cycle.extend_from_slice(&ctable.to_be_bytes());
    assert_eq!(read_plist(&cycle, 4 << 20), Err(ArchiveError::Malformed));
    assert_eq!(KeyedArchive::read(&future, 4 << 20).err(), Some(ArchiveError::UnsupportedVersion));

    let bomb_len = 8 * 1024 * 1024usize;
    let bomb_deflate = deflate_zeros_stream(bomb_len);
    let bomb_zip = build_zip(&[("Brush.archive", &bomb_deflate, 8, bomb_len as u64)]);
    let mut tight = BrushJobBudget::for_process().with_max_bytes(1 << 20);
    assert!(read_procreate(&mut Cursor::new(&bomb_zip), "bomb.brush", &mut tight, &cancel).is_err());

    let many_folders: Vec<PVal> = (0..270).map(|i| PVal::String(format!("f{i}"))).collect();
    let many_plist = super::plist::writer::write_plist(&PVal::Dict(std::collections::HashMap::from([
        ("name".into(), PVal::String("Huge".into())),
        ("brushes".into(), PVal::Array(many_folders)),
    ])));
    let mut entries: Vec<(String, Vec<u8>)> = vec![("brushset.plist".into(), many_plist)];
    for i in 0..270 {
        entries.push((format!("f{i}/Brush.archive"), ok_a.clone()));
    }
    let refs: Vec<(&str, &[u8], u16, u64)> = entries.iter().map(|(n, d)| (n.as_str(), d.as_slice(), 0, d.len() as u64)).collect();
    let huge = build_zip(&refs);
    let full = read_procreate(&mut Cursor::new(&huge), "huge.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(full.manifest.brushes.len(), 270);
}

#[test]
fn procreate_crc_failed_members_charge_cumulative_budget() {
    let cancel = AtomicBool::new(false);
    let ok = build_procreate_archive(|b| vec![("name", b.string("Keeper"))], 100_000);
    let bad_len = 128 * 1024usize;
    let bad_deflate = deflate_zeros_stream(bad_len);
    assert_ne!(layer_core::package::archive::crc32(&vec![0u8; bad_len]), 0);
    let plist = b"<plist><dict><key>name</key><string>CRC Set</string><key>brushes</key><array>\
        <string>good</string><string>b1</string><string>b2</string><string>b3</string><string>b4</string>\
        </array></dict></plist>";
    let archive = build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("good/Brush.archive", &ok, 0, ok.len() as u64),
        ("b1/Brush.archive", &bad_deflate, 8, bad_len as u64),
        ("b2/Brush.archive", &bad_deflate, 8, bad_len as u64),
        ("b3/Brush.archive", &bad_deflate, 8, bad_len as u64),
        ("b4/Brush.archive", &bad_deflate, 8, bad_len as u64),
    ]);
    let mut budget = BrushJobBudget::for_process().with_max_bytes(320 * 1024);
    let res = read_procreate(&mut Cursor::new(&archive), "crc.brushset", &mut budget, &cancel).unwrap();
    assert_eq!(res.manifest.brushes.len(), 1);
    assert_eq!(res.manifest.brushes[0].name, "Keeper");
    assert!(budget.used_bytes >= 2 * (bad_len as u64));
    assert!(budget.used_bytes <= budget.max_bytes);
    assert!(res.notes.contains(&BrushImportNote::ProcreateDamagedBrushes { count: 2 }));
    assert!(res.notes.contains(&BrushImportNote::ProcreateMemoryBudgetPartial { count: 1 }));
}

#[test]
fn procreate_damaged_zip64_directory_entry_skips_only_that_brush() {
    let cancel = AtomicBool::new(false);
    let first = build_procreate_archive(|b| vec![("name", b.string("First"))], 100_000);
    let middle = build_procreate_archive(|b| vec![("name", b.string("Middle"))], 100_000);
    let third = build_procreate_archive(|b| vec![("name", b.string("Third"))], 100_000);
    let plist = b"<plist><dict><key>name</key><string>Z64 Set</string><key>brushes</key><array>\
        <string>f1</string><string>f2</string><string>f3</string>\
        </array></dict></plist>";
    let mut archive = build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("f1/Brush.archive", &first, 0, first.len() as u64),
        ("f2/Brush.archive", &middle, 0, middle.len() as u64),
        ("f3/Brush.archive", &third, 0, third.len() as u64),
    ]);
    let broken_cd = archive
        .windows(4)
        .enumerate()
        .filter_map(|(i, w)| (w == b"PK\x01\x02").then_some(i))
        .nth(2)
        .unwrap();
    archive[broken_cd + 24..broken_cd + 28].copy_from_slice(&u32::MAX.to_le_bytes());

    let res = read_procreate(&mut Cursor::new(&archive), "z64.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let names: Vec<&str> = res.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["First", "Third"]);
    assert!(res.notes.contains(&BrushImportNote::ProcreateDamagedBrushes { count: 1 }));
}

#[test]
fn procreate_budget_exhausted_mid_brushset_keeps_accepted_brushes_with_note() {
    let cancel = AtomicBool::new(false);
    let b1 = build_procreate_archive(|b| vec![("name", b.string("One"))], 100_000);
    let b2 = build_procreate_archive(|b| vec![("name", b.string("Two"))], 100_000);
    let b3 = build_procreate_archive(|b| vec![("name", b.string("Three"))], 100_000);
    let mk_tip = |seed: u8| {
        let px: Vec<u8> = (0..64 * 64).map(|i| seed.wrapping_add(((i * 37) ^ (i >> 3)) as u8)).collect();
        layer_core::tip_masks::encode_tip_png(64, 64, &px).unwrap()
    };
    let (t1, t2, t3) = (mk_tip(11), mk_tip(73), mk_tip(199));
    let plist = b"<plist><dict><key>name</key><string>Tight Set</string><key>brushes</key><array>\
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
    let _ = read_procreate(&mut Cursor::new(&archive), "tight.brushset", &mut full, &cancel).unwrap();
    let two_only = build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("a/Brush.archive", &b1, 0, b1.len() as u64),
        ("a/Shape.png", &t1, 0, t1.len() as u64),
        ("b/Brush.archive", &b2, 0, b2.len() as u64),
        ("b/Shape.png", &t2, 0, t2.len() as u64),
    ]);
    let mut probe = BrushJobBudget::for_process();
    let _ = read_procreate(&mut Cursor::new(&two_only), "two.brushset", &mut probe, &cancel).unwrap();
    assert!(full.used_bytes > probe.used_bytes);
    let mid_cap = probe.used_bytes.max(archive.len() as u64) + (full.used_bytes - probe.used_bytes) / 2;
    assert!(mid_cap < full.used_bytes);

    let mut tight = BrushJobBudget::for_process().with_max_bytes(mid_cap);
    let partial = read_procreate(&mut Cursor::new(&archive), "tight.brushset", &mut tight, &cancel).unwrap();
    let names: Vec<&str> = partial.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["One", "Two"]);
    assert!(partial.notes.contains(&BrushImportNote::ProcreateMemoryBudgetPartial { count: 2 }));
    assert_eq!(partial.assets.len(), partial.manifest.required_assets().len());
}

#[test]
fn procreate_fuzz_smoke_handles_damaged_plist_nested_zip_bad_lengths_and_excess_expansion() {
    let cancel = AtomicBool::new(false);
    let ok = build_procreate_archive(|b| vec![("name", b.string("Seed"))], 100_000);
    let seed_brush = build_zip(&[("Brush.archive", &ok, 0, ok.len() as u64)]);
    let plist = b"<plist><dict><key>name</key><string>S</string><key>brushes</key><array><string>b1</string></array></dict></plist>";
    let seed_set = build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("b1/Brush.archive", &ok, 0, ok.len() as u64),
    ]);
    let mut state = 0x5EED_CAFE_1234_5678u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for i in 0..400usize {
        let mut data = match i % 4 {
            0 => seed_brush.clone(),
            1 => seed_set.clone(),
            2 => ok.clone(),
            _ => (0..(next() % 512) as usize).map(|_| next() as u8).collect(),
        };
        let mutations = 1 + (next() % 8) as usize;
        for _ in 0..mutations {
            if !data.is_empty() {
                match next() % 4 {
                    0 => {
                        let idx = (next() as usize) % data.len();
                        data[idx] ^= (next() & 0xFF) as u8;
                    }
                    1 => {
                        let cut = (next() as usize) % data.len();
                        data.truncate(cut);
                    }
                    2 => {
                        let idx = (next() as usize) % data.len();
                        let bad = [0xFFu8; 4];
                        let end = (idx + 4).min(data.len());
                        data[idx..end].copy_from_slice(&bad[..end - idx]);
                    }
                    _ => data.push((next() & 0xFF) as u8),
                }
            }
        }
        let prefix = &data[..data.len().min(8192)];
        let _ = classify_prefix(prefix, "fuzz.brushset");
        let _ = detect_brush_format(prefix, "fuzz.brush");
        let _ = super::plist::read_plist(&data, 256 * 1024);
        let mut budget = BrushJobBudget::for_process().with_max_bytes(2 << 20);
        let _ = read_procreate(&mut Cursor::new(&data), "fuzz.brushset", &mut budget, &cancel);
    }
}

fn fade_multiplier(brush: &PackBrush, target: layer_core::BrushTarget, progress: f32) -> f32 {
    let snapshot = brush.to_snapshot().unwrap();
    let mapping = snapshot.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::FadeSteps).unwrap();
    mapping.output_bias + mapping.output_scale * mapping.curve.sample(progress)
}

#[test]
fn imported_fades_end_strokes_while_explicit_smoothing_and_grain_values_stay_as_saved() {
    use super::plist::Value as PVal;
    let cancel = AtomicBool::new(false);
    let grain_png = layer_core::tip_masks::encode_tip_png(8, 8, &[90; 64]).unwrap();
    let procreate = |fields: Vec<(&'static str, PVal)>| {
        let archive = build_procreate_archive(|b| [vec![("name", b.string("Brush"))], fields].concat(), 100_000);
        let zip = build_zip(&[
            ("Brush.archive", &archive, 0, archive.len() as u64),
            ("Grain.png", &grain_png, 0, grain_png.len() as u64),
        ]);
        let read = read_procreate(&mut Cursor::new(&zip), "one.brush", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        read.manifest.brushes.into_iter().next().unwrap()
    };

    let fading = procreate(vec![
        ("dynamicsFalloff", PVal::Real(0.1)),
        ("plotSpacing", PVal::Real(0.1)),
        ("plotSmoothing", PVal::Real(0.0)),
        ("plotMovingAverageStabilization", PVal::Real(0.0)),
        ("grainDepth", PVal::Real(0.5)),
        ("textureBrightness", PVal::Real(0.0)),
        ("textureContrast", PVal::Real(0.0)),
    ]);
    let opacity_after = |brush: &PackBrush, length: f32| {
        let run_out = brush.options.as_ref().map_or(0.0, |o| o.run_out);
        1.0 - (run_out * (length / 33.0).cbrt()).clamp(0.0, 1.0)
    };
    assert!((opacity_after(&fading, 0.0) - 1.0).abs() < 1e-4);
    assert!(!fading.settings.contains_key("fade_steps") && fading.curves.is_empty());
    let faint = procreate(vec![("dynamicsFalloff", PVal::Real(0.043)), ("plotSpacing", PVal::Real(0.005))]);
    for (brush, length, procreate) in [(&fading, 2_200.0, 0.594), (&fading, 17_600.0, 0.189), (&fading, 33_000.0, 0.0), (&faint, 4_000.0, 0.788)] {
        let opacity = opacity_after(brush, length);
        assert!((opacity - procreate).abs() < 0.002, "{length} px: {opacity} against {procreate}");
    }
    assert_eq!(fading.settings.get("smoothing_strength"), Some(&0.0));
    assert_eq!(fading.settings.get("grain_brightness"), Some(&0.0));
    assert_eq!(fading.settings.get("grain_contrast"), Some(&0.0));

    let smoothed = procreate(vec![("plotSmoothing", PVal::Real(0.0)), ("plotFFTSmoothingAmount", PVal::Real(0.3))]);
    assert_eq!(smoothed.settings["smoothing_strength"], 0.0);
    assert!((smoothed.options.as_ref().unwrap().motion[0] - 0.3).abs() < 1e-6);
    let unset = procreate(vec![("grainDepth", PVal::Real(0.5)), ("textureContrast", PVal::Real(0.4))]);
    assert_eq!(unset.settings.get("smoothing_strength"), Some(&0.0));
    assert!(unset.curves.is_empty());
    assert_eq!(unset.settings.get("grain_brightness"), Some(&0.0));
    assert!((unset.settings["grain_contrast"] - 0.4).abs() < 1e-6);

    let pat = PsdPattern {
        mode: 1, width: 8, height: 8, name: "Paper".into(), id: "pat-paper".into(), palette: None, depth: 8,
        channels: vec![vec![128; 64]], alpha: None,
    };
    let photoshop_fade = photoshop_round("Fade")
        .with("useTipDynamics", Value::Boolean(true))
        .with("szVr", Value::Descriptor(Descriptor::new("brVr").with("bVTy", Value::Integer(1)).with("fStp", Value::Integer(40)).with("Mnm ", unit_f(b"#Prc", 0.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("pat-paper"))))
        .with("toolOptions", Value::Descriptor(Descriptor::new("PbTl").with("smoothing", Value::Boolean(false)).with("smoothingValue", unit_f(b"#Prc", 60.0))));
    let photoshop_smooth = photoshop_round("Smooth")
        .with("toolOptions", Value::Descriptor(Descriptor::new("PbTl").with("smoothing", Value::Boolean(true)).with("smoothingValue", unit_f(b"#Prc", 60.0))));
    let abr = write_v6_folders(2, &[], &[pat], &[photoshop_fade, photoshop_smooth, photoshop_round("Bare")], &[vec![], vec![], vec![]], true).unwrap();
    let parsed = read_abr(&abr, "fade.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let [faded, smooth, bare] = &parsed.manifest.brushes[..] else { panic!("three brushes expected") };
    assert_eq!(faded.settings.get("fade_steps"), Some(&40.0));
    let size = |progress| fade_multiplier(faded, layer_core::BrushTarget::Diameter, progress);
    assert!((size(0.0) - 1.0).abs() < 1e-4);
    assert!(size(1.0).abs() < 1e-4);
    assert_eq!(faded.settings.get("smoothing_strength"), Some(&0.0));
    assert_eq!(faded.settings.get("grain_brightness"), Some(&0.0));
    assert_eq!(faded.settings.get("grain_contrast"), Some(&0.0));
    assert!((smooth.settings["smoothing_strength"] - 0.6).abs() < 1e-6);
    assert_eq!(bare.settings.get("smoothing_strength"), None);
    assert!(bare.curves.is_empty());
}

fn pressure_response(brush: &PackBrush, target: layer_core::BrushTarget, pressure: f32) -> f32 {
    let snapshot = brush.to_snapshot().unwrap();
    snapshot.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Pressure).unwrap().curve.sample(pressure)
}

fn curve_keys(brush: &PackBrush) -> Vec<&'static str> {
    brush.curves.keys().map(|key| key.as_str()).collect()
}

#[test]
fn pressure_curves_keep_points_close_to_full_pressure() {
    use super::plist::Value as PVal;
    let steep = [(0.0, 0.0), (0.999995, 0.2), (1.0, 1.0)];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Steep".into()), SqlValue::Int(1)]]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB)", vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &steep))]]),
    ]);
    let clip = read_sut(&db, "steep.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap().manifest;
    let archive = build_procreate_archive(|b| {
        let points = steep.iter().map(|(x, y)| b.string(&format!("{{{x}, {y}}}"))).collect();
        let points = b.array(points);
        vec![("name", b.string("Steep")), ("dynamicsPressureSize", PVal::Real(0.9)), ("dynamicsPressureSizeCurve", b.object(&["SilicaCurve", "NSObject"], vec![("points", points)]))]
    }, 100_000);
    let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
    let procreate = read_procreate(&mut Cursor::new(&zip), "steep.brush", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap().manifest;
    let saved_clip = layer_ui::brush_pack::parse_manifest_strict(&serde_json::to_vec(&clip).unwrap()).unwrap();
    assert!((pressure_response(&saved_clip.brushes[0], layer_core::BrushTarget::Diameter, 1.0) - 1.0).abs() < 1e-3);
    let saved_procreate = layer_ui::brush_pack::parse_manifest_strict(&serde_json::to_vec(&procreate).unwrap()).unwrap();
    let expected_knots = vec![[0.0, 0.0], [0.999995, 0.2], [1.0, 1.0]];
    assert_eq!(
        saved_procreate.brushes[0].curves.get(&layer_ui::BrushCurveKey::Setting("size@pressure")),
        Some(&layer_ui::CurveChoice::Points(expected_knots.clone()))
    );
    let expected_natural = layer_core::NaturalCurveTable::from_knots(&expected_knots).sample(1.0);
    assert!((saved_procreate.brushes[0].to_snapshot().unwrap().natural_curve_sample(layer_core::ResponseChannel::PressureSize, 1.0) - expected_natural).abs() < 1e-6);
}

#[test]
fn imported_pressure_curves_stay_with_the_setting_they_shape() {
    use super::plist::Value as PVal;
    use layer_core::BrushTarget::{Diameter, Flow, Opacity};
    let cancel = AtomicBool::new(false);
    let firm = [(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)];
    let soft = [(0.0, 0.0), (0.5, 0.2), (1.0, 1.0)];

    let [uid_root, uid_a, uid_b] = [[1u8; 4], [2; 4], [3; 4]].map(|uid| uid.to_vec());
    let db = test_database(&[
        ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlValue::Blob(uid_root.clone())]]),
        (
            "Node",
            "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)",
            vec![
                vec![SqlValue::Blob(uid_root), SqlValue::Text("Root".into()), SqlValue::Int(0), SqlValue::Blob(uid_a.clone()), SqlValue::Blob(vec![0])],
                vec![SqlValue::Blob(uid_a), SqlValue::Text("Mixed".into()), SqlValue::Int(1), SqlValue::Blob(vec![0]), SqlValue::Blob(uid_b.clone())],
                vec![SqlValue::Blob(uid_b), SqlValue::Text("Quiet size".into()), SqlValue::Int(2), SqlValue::Blob(vec![0]), SqlValue::Blob(vec![0])],
            ],
        ),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB, BrushOpacityEffector BLOB, BrushFlowEffector BLOB)",
            vec![
                vec![
                    SqlValue::Int(1), SqlValue::Real(40.0),
                    SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &firm)),
                    SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &soft)),
                    SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &firm)),
                ],
                vec![
                    SqlValue::Int(2), SqlValue::Real(40.0),
                    SqlValue::Blob(make_effector(0x10, [100, 0, 0, 0], &firm)),
                    SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &soft)),
                    SqlValue::Null,
                ],
            ],
        ),
    ]);
    let read = read_sut(&db, "curves.sut", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let [mixed, quiet] = &read.manifest.brushes[..] else { panic!("two brushes expected") };
    assert_eq!(curve_keys(mixed), ["pressure", "opacity@pressure"]);
    assert!((pressure_response(mixed, Diameter, 0.5) - 0.65).abs() < 0.02);
    assert!((pressure_response(mixed, Flow, 0.5) - 0.65).abs() < 0.02);
    assert!((pressure_response(mixed, Opacity, 0.5) - 0.35).abs() < 0.02);
    assert_eq!(curve_keys(quiet), ["pressure"]);
    assert!((pressure_response(quiet, Opacity, 0.5) - 0.35).abs() < 0.02);

    let procreate = |amounts: [f64; 2], curves: &[(&'static str, &[(f64, f64)])]| {
        let archive = build_procreate_archive(|b| {
            let mut entries = vec![("name", b.string("Brush")), ("dynamicsPressureSize", PVal::Real(amounts[0])), ("dynamicsPressureOpacity", PVal::Real(amounts[1]))];
            for &(key, points) in curves {
                let points = points.iter().map(|(x, y)| b.string(&format!("{{{x}, {y}}}"))).collect();
                let points = b.array(points);
                entries.push((key, b.object(&["SilicaCurve", "NSObject"], vec![("points", points)])));
            }
            entries
        }, 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_procreate(&mut Cursor::new(&zip), "one.brush", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        read.manifest.brushes.into_iter().next().unwrap()
    };
    use layer_core::ResponseChannel::{PressureOpacity, PressureOverall, PressureSize};
    let overall = [(0.0, 0.0), (0.5, 0.6), (1.0, 1.0)];
    let own_size = procreate([0.9, 0.0], &[
        ("dynamicsPressureOverall", &overall), ("dynamicsPressureSizeCurve", &firm), ("dynamicsPressureOpacityCurve", &soft),
    ]);
    let snap_own = own_size.to_snapshot().unwrap();
    let c = snap_own.natural_curves.as_ref().unwrap();
    assert!(c.table(PressureOverall).is_some() && c.table(PressureSize).is_some() && c.table(PressureOpacity).is_some());
    let expected_overall_half = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]).sample(0.5);
    let expected_size_chained = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]).sample(expected_overall_half);
    assert!((c.sample_with_overall(PressureSize, 0.5) - expected_size_chained).abs() < 1e-6);

    let matching = procreate([0.9, 0.7], &[("dynamicsPressureSizeCurve", &firm), ("dynamicsPressureOpacityCurve", &firm)]);
    let snap_m = matching.to_snapshot().unwrap();
    let cm = snap_m.natural_curves.as_ref().unwrap();
    assert_eq!(distinct_tables(cm), 1);
    assert!(cm.table(PressureSize).unwrap().shares_storage_with(cm.table(PressureOpacity).unwrap()));

    let untouched_size = procreate([0.9, 0.0], &[("dynamicsPressureOverall", &overall), ("dynamicsPressureSizeCurve", &[(0.0, 0.0), (1.0, 1.0)])]);
    let snap_u = untouched_size.to_snapshot().unwrap();
    let cu = snap_u.natural_curves.as_ref().unwrap();
    assert!(cu.table(PressureOverall).is_some() && cu.table(PressureSize).is_none());

    let untouched_overall = procreate([0.9, 0.0], &[("dynamicsPressureOverall", &[(0.0, 0.0), (1.0, 1.0)]), ("dynamicsPressureSizeCurve", &firm)]);
    let snap_o = untouched_overall.to_snapshot().unwrap();
    let co = snap_o.natural_curves.as_ref().unwrap();
    assert!(co.table(PressureOverall).is_none() && co.table(PressureSize).is_some());

    let opacity_only = procreate([0.0, 0.7], &[("dynamicsPressureOpacityCurve", &soft)]);
    let snap_op = opacity_only.to_snapshot().unwrap();
    let cop = snap_op.natural_curves.as_ref().unwrap();
    assert!(cop.table(PressureSize).is_none() && cop.table(PressureOpacity).is_some());
    assert_eq!(cop.sample_with_overall(PressureSize, 0.5), 0.5);
}

#[test]
fn procreate_rotation_preserves_independent_simultaneous_channels() {
    let channels = |fields| {
        let s = procreate_brush(fields).to_snapshot().unwrap();
        let rel = s.options.as_deref().is_some_and(|o| o.roll_relative);
        (s.shape.angle_law, s.shape.follow_direction, s.shape.follow_tilt, s.shape.follow_twist, rel)
    };
    let sim = layer_core::AngleLaw::Simultaneous;
    assert_eq!(channels(vec![("shapeAzimuth", 1.0), ("shapeRotation", -0.5), ("shapeRoll", 1.0)]), (sim, -0.5, 1.0, 1.0, false));
    assert_eq!(channels(vec![("shapeRotation", 0.75), ("shapeRoll", 1.0), ("shapeRollMode", 1.0)]), (sim, 0.75, 1.0, 1.0, true));
    assert_eq!(channels(vec![("shapeRoll", 1.0)]), (sim, 0.0, 1.0, 1.0, false));
    assert_eq!(channels(vec![]), (sim, 0.0, 0.0, 0.0, false));
}

#[test]
fn procreate_spacing_offset_speed_spacing_and_radial_scatter_import_cleanly() {
    let tight = procreate_brush(vec![
        ("plotSpacingVersion", 1.0),
        ("plotSpacing", 0.0004),
        ("plotSpacingJitter", 0.0),
        ("plotSpacingSpeed", 0.5),
    ]);
    let snap_tight = tight.to_snapshot().unwrap();
    assert!((snap_tight.spacing - layer_core::decode_spacing(0.0004)).abs() < 1e-6);
    assert!((layer_core::spacing_offset_px(snap_tight.spacing) - 0.5004).abs() < 1e-4);
    assert_eq!(tight.settings.get("spacing_offset_px"), None);
    assert_eq!(snap_tight.options.as_ref().unwrap().spacing_speed, 0.05);
    assert_eq!(tight.settings.get("spacing@speed"), None);

    let zero_sp = procreate_brush(vec![("plotSpacing", 0.0)]).to_snapshot().unwrap();
    assert_eq!(zero_sp.spacing, layer_core::SPACING_FLOOR);
    assert_eq!(layer_core::spacing_offset_px(zero_sp.spacing), 0.5);

    let spaced = procreate_brush(vec![("plotSpacing", 0.5)]).to_snapshot().unwrap();
    assert!((spaced.spacing - layer_core::decode_spacing(0.5)).abs() < 1e-6);
    assert!((layer_core::spacing_offset_px(spaced.spacing) - 1.0).abs() < 1e-4);

    let scattered = procreate_brush(vec![("plotJitter", 0.8), ("plotJitterLongitudinal", 0.3)]);
    let snap_sc = scattered.to_snapshot().unwrap();
    assert!((snap_sc.path.jitter_across - layer_core::decode_scatter_diameters(0.8)).abs() < 1e-5);
    assert!((snap_sc.path.jitter_along - layer_core::decode_scatter_diameters(0.3)).abs() < 1e-5);
    assert!(snap_sc.path.scatter_radial);
    assert_eq!(snap_sc.path.particle_bias, 0.5);
}

#[test]
fn procreate_imports_edges_pressure_smoothing_and_preview_fields() {
    let brush = procreate_brush(vec![
        ("minSize", 0.1),
        ("maxSize", 2.0),
        ("plotSpacing", 0.0),
        ("dynamicsSpeedSize", 0.8),
        ("previewSize", 0.3),
        ("previewTiltEnabled", 1.0),
        ("previewTiltAngleOffset", -0.675),
        ("previewWetMixEnabled", 0.0),
        ("wetEdgesAmount", 0.35),
        ("burntEdgesAmount", 0.25),
        ("dynamicsPressureSmoothing", 0.15),
        ("minOpacity", 1.0),
        ("maxOpacity", 1.0),
        ("dynamicsPressureOpacity", 0.8),
    ]);
    let snap = brush.to_snapshot().unwrap();
    let unit = 256.0 * 0.8157;
    assert_eq!(brush.settings.get("minimum_size"), None);
    assert_eq!(brush.settings.get("maximum_size"), None);
    assert!((snap.bounds.minimum_size - 0.1 * unit).abs() < 1e-3);
    assert!((snap.bounds.maximum_size - unit).abs() < 1e-3);
    let (resolved_min, resolved_max) = snap.resolved_size_bounds();
    assert!((resolved_min - 0.1 * unit).abs() < 1e-3);
    assert!((resolved_max - unit).abs() < 1e-3);
    assert_eq!(snap.rendering.wet_edge, 0.35);
    assert_eq!(snap.rendering.burnt_edge, 0.25);
    assert_eq!(snap.stabilization.pressure_smoothing, 0.15);
    assert_eq!(brush.settings.get("opacity@pressure"), Some(&0.8));
    assert_eq!([snap.bounds.minimum_opacity, snap.bounds.maximum_opacity], [1.0, 1.0]);
    let preview = snap.options.as_deref().and_then(|o| o.preview).unwrap();
    assert!(preview.tilt_enabled && (preview.tilt_offset + 0.675).abs() < 1e-6);
    assert!(!preview.wet_mix);
    assert!((preview.size - 0.3).abs() < 1e-6);
}

#[test]
fn procreate_longitudinal_scatter_inheritance_and_curves() {
    use layer_core::ResponseChannel::{PlotJitter, PlotJitterLongitudinal};
    use layer_core::TiltGateChannel::{ScatterAcross, ScatterAlong};
    let lat_curve = &[(0.0, 0.2), (0.5, 0.9), (1.0, 1.0)];
    let long_curve = &[(0.0, 0.8), (1.0, 0.1)];

    let inherited = procreate_brush_with_curves(
        vec![("plotJitter", 1.5), ("plotJitterTilt", 1.0), ("plotJitterTiltAngle", 0.6), ("dynamicsTiltAngle", 0.35)],
        &[("dynamicsPressurePlotJitterCurve", lat_curve)],
        &[],
    ).to_snapshot().unwrap();
    let ext_inh = inherited.options.as_ref().unwrap();
    let expected_lat = layer_core::decode_scatter_diameters(1.5);
    assert!((inherited.path.jitter_across - expected_lat).abs() < 1e-5);
    assert!((inherited.path.jitter_along - expected_lat).abs() < 1e-5);
    assert!(ext_inh.tilt_enabled(ScatterAcross) && ext_inh.tilt_enabled(ScatterAlong));
    assert_eq!(ext_inh.effective_tilt_angle(ScatterAcross), 0.6);
    assert_eq!(ext_inh.effective_tilt_angle(ScatterAlong), 0.6);
    let c_inh = inherited.natural_curves.as_ref().unwrap();
    assert!(c_inh.table(PlotJitter).unwrap().shares_storage_with(c_inh.table(PlotJitterLongitudinal).unwrap()));

    let overridden = procreate_brush_with_curves(
        vec![
            ("plotJitter", 1.5), ("plotJitterTilt", 1.0), ("plotJitterTiltAngle", 0.6),
            ("plotJitterLongitudinalTilt", 0.0), ("plotJitterLongitudinalTiltAngle", 0.25),
        ],
        &[("dynamicsPressurePlotJitterCurve", lat_curve), ("dynamicsPressurePlotJitterLongitudinalCurve", long_curve)],
        &[],
    ).to_snapshot().unwrap();
    let ext_ov = overridden.options.as_ref().unwrap();
    assert!((overridden.path.jitter_along - expected_lat).abs() < 1e-5);
    assert!(!ext_ov.tilt_enabled(ScatterAlong));
    assert_eq!(ext_ov.effective_tilt_angle(ScatterAlong), 0.25);
    let c_ov = overridden.natural_curves.as_ref().unwrap();
    assert!(!c_ov.table(PlotJitter).unwrap().shares_storage_with(c_ov.table(PlotJitterLongitudinal).unwrap()));

    let present_zero = procreate_brush_with_curves(
        vec![
            ("plotJitter", 1.5), ("plotJitterLongitudinal", 0.0),
            ("plotJitterTilt", 1.0), ("plotJitterTiltAngle", 0.6), ("dynamicsTiltAngle", 0.35),
        ],
        &[("dynamicsPressurePlotJitterCurve", lat_curve)],
        &[],
    ).to_snapshot().unwrap();
    let ext_zero = present_zero.options.as_ref().unwrap();
    assert_eq!(present_zero.path.jitter_along, 0.0);
    assert!(!ext_zero.tilt_enabled(ScatterAlong));
    assert_eq!(ext_zero.effective_tilt_angle(ScatterAlong), 0.35);
    assert!(present_zero.natural_curves.as_ref().unwrap().table(PlotJitterLongitudinal).is_none());
    assert_eq!(present_zero.natural_curves.as_ref().unwrap().sample(PlotJitterLongitudinal, 0.5), 1.0);

    let default_global = procreate_brush(vec![("plotJitter", 1.5), ("plotJitterLongitudinal", 0.3), ("plotJitterTiltAngle", 0.7)]).to_snapshot().unwrap();
    let ext_def = default_global.options.as_ref().unwrap();
    assert_eq!(ext_def.global_tilt_angle, 0.1);
    assert_eq!(ext_def.effective_tilt_angle(ScatterAlong), 0.1);
}

#[test]
fn procreate_transfer_bits_legacy_reset_and_wet_gate() {
    use layer_core::BrushAccumulation::{Capped, Flow, Gradual, Max};
    let check = |fields: Vec<(&'static str, f64)>| {
        let s = procreate_brush(fields).to_snapshot().unwrap();
        (s.rendering.accumulation, s.is_recursive_mixing(), s.transfer_unset(), s.wet_mix.dilution)
    };
    assert_eq!(check(vec![("renderingMaxTransfer", 1.0), ("dynamicsMix", 0.4)]), (Max, false, false, 0.4));
    assert_eq!(check(vec![("renderingMaxTransfer", 1.0), ("renderingModulatedTransfer", 1.0)]), (Capped, false, false, 0.0));
    assert_eq!(check(vec![]), (Flow, false, false, 0.0));
    assert_eq!(check(vec![("renderingModulatedTransfer", 1.0)]), (Gradual, false, false, 0.0));
    assert_eq!(check(vec![("renderingRecursiveMixing", 1.0), ("renderingModulatedTransfer", 1.0)]), (Gradual, true, false, 0.0));
    assert_eq!(check(vec![("renderingRecursiveMixing", 1.0)]), (Flow, true, false, 0.0));
    assert_eq!(check(vec![("renderingRecursiveMixing", 1.0), ("renderingMaxTransfer", 1.0)]), (Max, true, true, 0.0));
    assert_eq!(check(vec![("renderingRecursiveMixing", 1.0), ("renderingMaxTransfer", 1.0), ("renderingModulatedTransfer", 1.0)]), (Capped, true, true, 0.0));

    assert_eq!(check(vec![("dynamicsRenderType", 0.0), ("dynamicsMix", 0.8)]), (Flow, true, false, 0.0));
    assert_eq!(check(vec![("dynamicsRenderType", 1.0), ("dynamicsMix", 0.8)]), (Flow, false, false, 0.0));
    assert_eq!(check(vec![("dynamicsRenderType", 2.0), ("dynamicsMix", 0.8)]), (Max, false, false, 0.0));
    assert_eq!(check(vec![("dynamicsRenderType", 3.0), ("dynamicsMix", 0.8)]), (Flow, true, false, 0.8));
    assert_eq!(check(vec![("dynamicsGlaze", 1.0), ("dynamicsMix", 0.8)]), (Flow, false, false, 0.0));
    assert_eq!(check(vec![("dynamicsGlaze", 0.0), ("dynamicsMix", 0.8)]), (Flow, true, false, 0.8));
    assert_eq!(check(vec![("dynamicsMix", -0.3)]), (Flow, false, false, 0.0));
}

#[test]
fn procreate_independent_filters_and_alpha_cutoff() {
    use layer_core::AlphaCutoff;
    let s_default = procreate_brush(vec![]).to_snapshot().unwrap();
    let e_default = s_default.options.as_ref().unwrap();
    assert_eq!((s_default.rendering.anti_aliasing, e_default.classic_tip_lod, e_default.sharp_grain, s_default.rendering.alpha_cutoff()), (true, false, false, AlphaCutoff::Off));

    let s_sharp = procreate_brush(vec![("shapeFilter", 0.0), ("shapeFilterMode", 1.0), ("textureFilter", 0.0), ("alphaThreshold", 1.0), ("alphaThresholdAmount", 0.0)]).to_snapshot().unwrap();
    let e_sharp = s_sharp.options.as_ref().unwrap();
    assert_eq!((s_sharp.rendering.anti_aliasing, e_sharp.classic_tip_lod, e_sharp.sharp_grain, s_sharp.rendering.alpha_cutoff()), (false, false, true, AlphaCutoff::Hard(1.0 / 255.0)));

    let s_classic = procreate_brush(vec![("shapeFilter", 1.0), ("shapeFilterMode", 1.0), ("textureFilter", 1.0), ("textureFilterMode", 0.0), ("alphaThreshold", 1.0)]).to_snapshot().unwrap();
    let e_classic = s_classic.options.as_ref().unwrap();
    assert_eq!((s_classic.rendering.anti_aliasing, e_classic.classic_tip_lod, e_classic.sharp_grain, s_classic.rendering.alpha_cutoff()), (true, true, false, AlphaCutoff::Hard(1.0 / 255.0)));
    assert_eq!(e_classic.shape_lod_ceiling(), 4);
}

#[test]
fn procreate_paired_sliders_finger_pressures_and_raw_defaults() {
    use layer_core::{ANALYTIC_UNIT_SCALE, SIZE_UNIT_PX, ToolSliderPair, ToolSlot};
    let brush = procreate_brush(vec![
        ("previewSize", 0.4),
        ("paintSize", 0.25), ("paintOpacity", 0.8),
        ("smudgeSize", 0.5),
        ("eraseSize", 0.75), ("eraseOpacity", 0.3),
        ("paintPressure", 0.6), ("smudgePressure", 0.45), ("erasePressure", f64::NAN),
        ("maxSize", f64::NAN),
    ]);
    let snap = brush.to_snapshot().unwrap();
    let ext = snap.options.as_ref().unwrap();
    assert!(!ext.spacing_caps_size);
    assert!((snap.bounds.maximum_size - SIZE_UNIT_PX * ANALYTIC_UNIT_SCALE).abs() < 1e-3);
    assert_eq!(snap.bounds.minimum_size, 1.0);
    assert_eq!(ext.tool_pairs[ToolSlot::Paint as usize], Some(ToolSliderPair::from_raw(0.25, 0.8)));
    assert_eq!(ext.tool_pairs[ToolSlot::Smudge as usize], None);
    assert_eq!(ext.effective_pair(ToolSlot::Smudge), ToolSliderPair::preview_fallback(0.4));
    assert_eq!(ext.tool_pairs[ToolSlot::Erase as usize], Some(ToolSliderPair::from_raw(0.75, 0.3)));
    assert_eq!(ext.finger_pressure, [0.6, 0.45, 1.0]);
    assert!((snap.hardness - 0.92).abs() < 1e-6);
    assert_eq!(snap.stabilization.strength, 0.0);
    assert_eq!(snap.spacing, layer_core::SPACING_FLOOR);
}

#[test]
fn procreate_extended_brush_round_trips_through_capybrushes_v4_editing_state_and_user_edits() {
    use layer_core::{AlphaCutoff, BrushAccumulation, ResponseChannel};
    let curve_a = &[(0.0, 0.0), (0.3, 0.8), (1.0, 1.0)];
    let curve_b = &[(0.0, 1.0), (0.5, 0.4), (1.0, 0.0)];
    let brush = procreate_brush_with_curves(
        vec![
            ("maxSize", 4.0), ("minSize", 0.1), ("plotSpacing", 0.0), ("plotSpacingJitter", 1.5),
            ("plotSpacingSpeed", 0.8), ("paintSize", 0.5), ("paintOpacity", 0.7),
            ("smudgeSize", 0.3), ("smudgeOpacity", 0.9), ("paintPressure", 0.65),
            ("minOpacity", 0.8), ("maxOpacity", 0.5), ("renderingMaxTransfer", 1.0), ("renderingModulatedTransfer", 1.0),
            ("alphaThreshold", 1.0), ("alphaThresholdAmount", 0.0),
        ],
        &[
            ("dynamicsPressureOverall", curve_a),
            ("dynamicsPressureSizeCurve", curve_b),
            ("dynamicsPressurePlotJitterCurve", curve_a),
            ("dynamicsPressurePlotSpacingJitter", curve_b),
            ("dynamicsPressureShapeRoundessVerticalJitterCurve", curve_a),
            ("dynamicsPressureShapeRoundessHorizontalJitterCurve", curve_b),
            ("dynamicsPressureCharge", curve_a),
        ],
        &[],
    );
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.brushes.push(brush.clone());
    let raw_json = serde_json::to_string(&manifest).unwrap();
    assert!(!raw_json.contains("compiled") && !raw_json.contains("natural_curves"));

    let mut archive_bytes = Vec::new();
    write_capybrushes(&mut archive_bytes, &manifest.into_pack().unwrap(), |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let reread = read_capybrushes(&mut Cursor::new(archive_bytes), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let snap = reread.pack.brushes[0].painted().unwrap();
    assert_eq!(as_recipe(&snap), as_recipe(&brush.to_snapshot().unwrap()));
    let unit = layer_core::SIZE_UNIT_PX * layer_core::ANALYTIC_UNIT_SCALE;
    assert!((snap.bounds.maximum_size - unit).abs() < 1e-3);
    assert!((snap.resolved_size_bounds().1 - unit).abs() < 1e-3);
    assert_eq!(snap.rendering.accumulation, BrushAccumulation::Capped);
    assert_eq!(snap.rendering.alpha_cutoff(), AlphaCutoff::Hard(1.0 / 255.0));
    assert_eq!([snap.bounds.minimum_opacity, snap.bounds.maximum_opacity], [0.8, 0.5]);
    let compiled = snap.natural_curves.as_ref().unwrap();
    assert_eq!(distinct_tables(compiled), 2);
    assert!(compiled.table(ResponseChannel::ShapeRoundnessVerticalJitter).is_some());
    assert!(compiled.table(ResponseChannel::ShapeRoundnessHorizontalJitter).is_some());
    assert!(compiled.table(ResponseChannel::PlotJitterLongitudinal).is_some());
    assert!(compiled.table(ResponseChannel::PressureOverall).unwrap().shares_storage_with(
        compiled.table(ResponseChannel::PlotJitterLongitudinal).unwrap()
    ));

    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let own_id = layer_ui::OWN_BRUSH_FIRST;
    let saved_json = serde_json::json!({
        "version": 1,
        "tools": {
            "brushes": {
                own_id.to_string(): {
                    "base": brush.base_preset().unwrap() as u32,
                    "name": brush.name,
                    "settings": brush.settings,
                    "colors": brush.colors,
                    "curves": brush.curves,
                    "tip": brush.tip,
                    "second_tip": brush.second_tip,
                    "texture": brush.texture,
                    "brush_type": brush.brush_type,
                    "options": brush.options,
                    "uid": brush.uid,
                    "meta": brush.meta,
                    "generation": 1
                }
            }
        }
    });
    let saved_text = serde_json::to_string(&saved_json).unwrap();
    let mut reloaded = layer_ui::EditingState::restore(&saved_text, &loc);
    let reloaded_snap = reloaded.tools.brush(own_id).unwrap();
    assert_eq!(as_recipe(&reloaded_snap), as_recipe(&snap));

    reloaded.tools.set_override(own_id, "spacing", 0.5, &loc).unwrap();
    reloaded.tools.set_override(own_id, "alpha_threshold", 0.4, &loc).unwrap();
    reloaded.tools.set_override(own_id, "overlap", f32::from(BrushAccumulation::Flow as u8), &loc).unwrap();
    reloaded.tools.set_override(own_id, "size", 320.0, &loc).unwrap();
    reloaded.tools.set_override(own_id, "opacity", 0.35, &loc).unwrap();
    reloaded.tools.curves.entry(own_id).or_default().insert(
        layer_ui::BrushCurveKey::parse("size@pressure").unwrap(),
        layer_ui::CurveChoice::Points(vec![[0.0, 0.0], [0.5, 0.9], [1.0, 1.0]]),
    );
    let edited = reloaded.tools.brush(own_id).unwrap();
    assert_eq!(edited.spacing, 0.5);
    assert_eq!(edited.resolved_size_bounds().1, 320.0);
    assert_eq!(edited.rendering.alpha_cutoff(), AlphaCutoff::Hard(0.4));
    assert_eq!(edited.rendering.accumulation, BrushAccumulation::Flow);
    assert_eq!(edited.diameter, 320.0);
    assert_eq!(edited.opacity, 0.35);
    let expected_edited = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.9], [1.0, 1.0]]).sample(0.5);
    assert!((edited.natural_curve_sample(ResponseChannel::PressureSize, 0.5) - expected_edited).abs() < 1e-6);

    let mut corrupt_options = saved_json;
    corrupt_options["tools"]["brushes"][own_id.to_string()]["options"] = serde_json::json!({"spacing_speed": -5.0});
    let lenient = layer_ui::EditingState::restore(&corrupt_options.to_string(), &loc);
    assert_eq!(lenient.tools.brush(own_id).unwrap().options.unwrap().spacing_speed, 0.0);
    let style = layer_render::DabStyle::for_brush(&snap, layer_core::StrokeTool::Brush);
    assert!((style.opacity - (0.8 + (0.5 - 0.8) * snap.opacity)).abs() < 1e-5);
}

#[test]
fn procreate_all_39_pressure_graphs_load_independently_with_correct_absent_defaults() {
    use layer_core::ResponseChannel;
    const ALL_39: [(&str, ResponseChannel, bool); 39] = [
        ("dynamicsPressureOverall", ResponseChannel::PressureOverall, true),
        ("dynamicsPressureSizeCurve", ResponseChannel::PressureSize, true),
        ("dynamicsPressureOpacityCurve", ResponseChannel::PressureOpacity, true),
        ("dynamicsPressurePlotJitterCurve", ResponseChannel::PlotJitter, false),
        ("dynamicsPressurePlotJitterLongitudinalCurve", ResponseChannel::PlotJitterLongitudinal, false),
        ("dynamicsPressureStampCountCurve", ResponseChannel::StampCount, false),
        ("dynamicsPressureStampCountJitterCurve", ResponseChannel::StampCountJitter, false),
        ("dynamicsPressureSizeJitterCurve", ResponseChannel::SizeJitter, false),
        ("dynamicsPressureOpacityJitterCurve", ResponseChannel::OpacityJitter, false),
        ("dynamicsPressureShapeScatterCurve", ResponseChannel::ShapeScatter, false),
        ("dynamicsPressureShapeRoundessVerticalJitterCurve", ResponseChannel::ShapeRoundnessVerticalJitter, false),
        ("dynamicsPressureShapeRoundessHorizontalJitterCurve", ResponseChannel::ShapeRoundnessHorizontalJitter, false),
        ("dynamicsPressureGrainMovementCurve", ResponseChannel::GrainMovement, false),
        ("dynamicsPressureGrainScaleCurve", ResponseChannel::GrainScale, false),
        ("dynamicsPressureGrainZoomCurve", ResponseChannel::GrainZoom, false),
        ("dynamicsPressureGrainDepthCurve", ResponseChannel::GrainDepth, false),
        ("dynamicsPressureGrainDepthJitterCurve", ResponseChannel::GrainDepthJitter, false),
        ("dynamicsPressureGradeCurve", ResponseChannel::Grade, false),
        ("dynamicsPressureBlurCurve", ResponseChannel::Blur, false),
        ("dynamicsPressureBlurJitterCurve", ResponseChannel::BlurJitter, false),
        ("dynamicsPressureWetnessCurve", ResponseChannel::Wetness, false),
        ("dynamicsPressureHueCurve", ResponseChannel::Hue, false),
        ("dynamicsPressureSaturationCurve", ResponseChannel::Saturation, false),
        ("dynamicsPressureBrightnessCurve", ResponseChannel::Brightness, false),
        ("dynamicsPressureSecondaryColorCurve", ResponseChannel::SecondaryColor, false),
        ("dynamicsPressureHueJitterCurve", ResponseChannel::HueJitter, false),
        ("dynamicsPressureSaturationJitterCurve", ResponseChannel::SaturationJitter, false),
        ("dynamicsPressureLightnessJitterCurve", ResponseChannel::LightnessJitter, false),
        ("dynamicsPressureDarknessJitterCurve", ResponseChannel::DarknessJitter, false),
        ("dynamicsPressureSecondaryColorJitterCurve", ResponseChannel::SecondaryColorJitter, false),
        ("dynamicsPressureTransferModulationCurve", ResponseChannel::TransferModulation, true),
        ("dynamicsPressureBleedCurve", ResponseChannel::Bleed, true),
        ("dynamicsPressureShapeRoundnessCurve", ResponseChannel::ShapeRoundness, true),
        ("dynamicsPressureDilutionCurve", ResponseChannel::Dilution, true),
        ("dynamicsPressureCharge", ResponseChannel::Charge, false),
        ("dynamicsPressureAttackCurve", ResponseChannel::Attack, true),
        ("dynamicsPressureWetPullCurve", ResponseChannel::WetPull, true),
        ("dynamicsPressureSmudgePullCurve", ResponseChannel::SmudgePull, true),
        ("dynamicsPressurePlotSpacingJitter", ResponseChannel::PlotSpacingJitter, false),
    ];

    let empty_snap = procreate_brush(vec![]).to_snapshot().unwrap();
    let empty_compiled = empty_snap.natural_curves.as_ref().unwrap();
    for &(_, ch, is_through) in &ALL_39 {
        assert_eq!(ch.is_through(), is_through, "{ch:?}");
        assert!(empty_compiled.table(ch).is_none(), "{ch:?}");
        assert_eq!(empty_compiled.sample(ch, 0.37), if is_through { 0.37 } else { 1.0 }, "{ch:?}");
    }

    let curves: Vec<(&'static str, &[(f64, f64)])> = ALL_39.iter().map(|&(k, _, _)| (k, &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)][..])).collect();
    let full = procreate_brush_with_curves(vec![("plotJitterLongitudinal", 0.5)], &curves, &[]).to_snapshot().unwrap();
    let compiled = full.natural_curves.as_ref().unwrap();
    assert_eq!(distinct_tables(compiled), 1);
    for &(_, ch, _) in &ALL_39 {
        assert!(compiled.table(ch).is_some(), "missing {ch:?}");
    }
}

#[test]
fn procreate_decodes_independent_filters_and_pressure_response_lanes() {
    let split = procreate_brush(vec![
        ("plotSmoothing", 0.25),
        ("dynamicsPressureSmoothing", 0.4),
        ("plotMovingAverageStabilization", 0.6),
        ("plotFFTSmoothingAmount", 0.8),
        ("plotFFTSmoothingBias", 0.35),
        ("dynamicsPressureSizeSpeed", 0.1),
        ("dynamicsPressureOpacitySpeed", 0.2),
        ("dynamicsPressureBleedSpeed", 0.3),
        ("dynamicsPressureResponse", 0.45),
    ]);
    assert_eq!(split.settings.get("input_filter"), Some(&1.0));
    assert_eq!(split.settings.get("smoothing_strength"), Some(&0.25));
    assert_eq!(split.settings.get("pressure_smoothing"), Some(&0.4));
    let snap = split.to_snapshot().unwrap();
    assert_eq!(snap.stabilization.filter, layer_core::InputFilter::Ordered);
    assert_eq!(snap.stabilization.strength, 0.25);
    assert_eq!(snap.stabilization.pressure_smoothing, 0.4);
    let opts = snap.options.as_ref().unwrap();
    assert_eq!(opts.motion, [0.8, 0.35, 0.6]);
    assert_eq!(opts.lane_response, [0.1, 0.2, 0.3, 0.45, 0.45]);

    let overridden = procreate_brush(vec![
        ("dynamicsPressureSizeSpeed", 0.1),
        ("dynamicsPressureOpacitySpeed", 0.2),
        ("dynamicsPressureBleedSpeed", 0.3),
        ("dynamicsPressureResponse", 0.45),
        ("dynamicsPressureSpeed", 0.72),
    ])
    .to_snapshot()
    .unwrap();
    assert_eq!(overridden.options.as_ref().unwrap().lane_response, [0.72; 5]);
}

fn eval_contacts(brush: &layer_core::BrushSnapshot, pressure: f32) -> Vec<layer_render::Dab> {
    let mut generator = layer_engine::DabGenerator::new(layer_core::color::RgbSpace::Srgb);
    let point = layer_core::StrokePoint {
        position: layer_core::Point { x: 4.0, y: 4.0 },
        pressure,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 0,
    };
    brush.validate().unwrap();
    generator.cursor_contacts(point, brush)
}

fn stroke_dabs(brush: &layer_core::BrushSnapshot, points: Vec<layer_core::StrokePoint>) -> Vec<layer_render::Dab> {
    let stroke = layer_core::Stroke::new(
        layer_core::StrokeId(1),
        layer_core::SourceTarget::Paint(layer_core::PaintHandle::from_index(1)),
        layer_core::StrokeTool::Brush,
        brush.clone(),
        points,
    ).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::RgbSpace::Srgb, &mut dabs);
    dabs
}

fn eval_stroke(brush: &layer_core::BrushSnapshot, pressure: f32) -> Vec<layer_render::Dab> {
    let down = layer_core::StrokePoint {
        position: layer_core::Point { x: 10.0, y: 10.0 },
        pressure,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 0,
    };
    let moved = layer_core::StrokePoint {
        position: layer_core::Point { x: 40.0, y: 10.0 },
        pressure,
        tilt: [0.0, 0.0],
        twist: 0.0,
        elapsed_micros: 16_000,
    };
    stroke_dabs(brush, vec![down, moved])
}

#[test]
fn bounds_panics_inverted_opacity_zero_max_size_and_legacy_v4_overrides_are_safe() {
    let mut inv_op = procreate_brush(vec![("minOpacity", 0.8), ("maxOpacity", 0.5), ("paintSize", 0.5), ("paintOpacity", 0.5)])
        .to_snapshot()
        .unwrap();
    assert_eq!([inv_op.bounds.minimum_opacity, inv_op.bounds.maximum_opacity], [0.8, 0.5]);
    assert!((layer_render::DabStyle::for_brush(&inv_op, layer_core::StrokeTool::Brush).opacity - 0.65).abs() < 1e-6);
    inv_op.opacity = 0.0;
    assert!((layer_render::DabStyle::for_brush(&inv_op, layer_core::StrokeTool::Brush).opacity - 0.8).abs() < 1e-6);
    assert!(!eval_stroke(&inv_op, 1.0).is_empty());
    inv_op.opacity = 1.0;
    assert!((layer_render::DabStyle::for_brush(&inv_op, layer_core::StrokeTool::Brush).opacity - 0.5).abs() < 1e-6);
    let inv_dabs = eval_contacts(&inv_op, 1.0);
    assert!(!inv_dabs.is_empty());
    assert!((inv_dabs[0].color_rgba_linear[3] - inv_op.color_rgba_linear[3]).abs() < 1e-6);

    let zero_max = procreate_brush(vec![("maxSize", 0.0)]).to_snapshot().unwrap();
    assert_eq!(zero_max.bounds.minimum_size, 0.5);
    assert_eq!(zero_max.bounds.maximum_size, 0.5);
    assert_eq!(zero_max.resolved_size_bounds(), (0.5, 0.5));
    let zero_style = layer_render::DabStyle::for_brush(&zero_max, layer_core::StrokeTool::Brush);
    assert_eq!(zero_style.diameter, 0.5);
    let zero_dabs = eval_contacts(&zero_max, 1.0);
    assert!((zero_dabs[0].radii[0] * 2.0 - 0.5).abs() < 1e-5);
    assert!(!eval_stroke(&zero_max, 1.0).is_empty());

    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let mut tools = layer_ui::ToolMemory::default();
    let legacy_id = DefaultBrushPreset::Paintbrush as u32;
    tools.overrides.entry(legacy_id).or_default().insert("min_size".into(), 80.0);
    tools.overrides.entry(legacy_id).or_default().insert("max_size".into(), 20.0);
    tools.overrides.entry(legacy_id).or_default().insert("min_opacity".into(), 0.8);
    tools.overrides.entry(legacy_id).or_default().insert("max_opacity".into(), 0.3);
    tools.set_override(legacy_id, "opacity", 0.5, &loc).unwrap();
    let legacy = tools.brush(legacy_id).unwrap();
    assert_eq!([legacy.bounds.minimum_size, legacy.bounds.maximum_size], [80.0, 20.0]);
    assert_eq!(legacy.resolved_size_bounds(), (20.0, 20.0));
    assert!((layer_render::DabStyle::for_brush(&legacy, layer_core::StrokeTool::Brush).opacity - 0.55).abs() < 1e-5);
    let legacy_dabs = eval_contacts(&legacy, 1.0);
    assert!((legacy_dabs[0].radii[0] * 2.0 - 20.0).abs() < 1e-4);
    assert!(!eval_stroke(&legacy, 1.0).is_empty());
}

#[test]
fn an_earlier_imports_spacing_limits_its_size_and_an_own_brush_keeps_that_size() {
    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let unit_analytic = layer_core::SIZE_UNIT_PX * layer_core::ANALYTIC_UNIT_SCALE;

    let capped = |fields| {
        let mut brush = procreate_brush(fields);
        brush.options.as_mut().unwrap().spacing_caps_size = true;
        for key in ["min_size", "max_size"] { brush.settings.remove(key); }
        brush
    };
    let mut spaced = capped(vec![("plotSpacing", 0.2), ("paintSize", 1.0), ("paintOpacity", 1.0)]);
    spaced.settings.insert("max_size".into(), 4.0 * unit_analytic);
    spaced.settings.insert("size".into(), 4.0 * unit_analytic);
    let wide_snap = spaced.to_snapshot().unwrap();
    let wide_upper = wide_snap.resolved_size_bounds().1;
    assert!((wide_upper - 4.0 * unit_analytic).abs() < 1e-2);
    spaced.settings.insert("spacing".into(), layer_core::SPACING_FLOOR);
    let tight_snap = spaced.to_snapshot().unwrap();
    let tight_upper = tight_snap.resolved_size_bounds().1;
    assert!((tight_upper - unit_analytic).abs() < 1e-2);
    assert!((layer_render::DabStyle::for_brush(&tight_snap, layer_core::StrokeTool::Brush).diameter - tight_upper).abs() < 1e-2);
    assert!(tight_snap.conservative_radius() < wide_snap.conservative_radius() * 0.4);
    let tight_cursor = eval_contacts(&tight_snap, 1.0);
    assert!(tight_cursor[0].radii[0] * 2.0 <= tight_upper + 1e-3);
    let tight_stroke = eval_stroke(&tight_snap, 1.0);
    assert!(tight_stroke.iter().all(|d| d.radii[0] * 2.0 <= tight_upper + 1e-3));

    let analytic_brush = capped(vec![("plotSpacing", 0.0)]);
    let id = layer_ui::OWN_BRUSH_FIRST;
    let saved = serde_json::json!({"version": 1, "tools": {"brushes": {id.to_string(): {
        "base": analytic_brush.base_preset().unwrap() as u32, "name": analytic_brush.name,
        "settings": analytic_brush.settings, "tip": analytic_brush.tip, "options": analytic_brush.options,
        "uid": analytic_brush.uid, "generation": 1
    }}}});
    let mut state = layer_ui::EditingState::restore(&saved.to_string(), &loc);
    assert!((state.tools.brush(id).unwrap().resolved_size_bounds().1 - unit_analytic).abs() < 1e-2);

    state.tools.tips.insert(id, SavedBrushTip::image(layer_core::SPLATTER_TIP_ASSET.into()));
    state.tools.set_override(id, "spacing", 0.2, &loc).unwrap();
    let edited = state.tools.brush(id).unwrap();
    assert!(matches!(edited.tip, layer_core::BrushTip::Mask(_)));
    assert!((edited.resolved_size_bounds().1 - unit_analytic).abs() < 1e-2, "an own brush keeps the largest size it had");
}

#[test]
fn procreate_curves_check_full_input_reject_over_limit_and_accept_repeated_outer_braces() {
    let mut dup_flat = vec![(0.0, 0.0); layer_core::MAX_NATURAL_CURVE_KNOTS];
    dup_flat.push((1.0, 0.0));
    let flat_snap = procreate_brush_with_curves(vec![], &[("dynamicsPressureOverall", &dup_flat)], &[])
        .to_snapshot()
        .unwrap();
    assert_eq!(flat_snap.natural_curve_sample(layer_core::ResponseChannel::PressureOverall, 1.0), 0.0);

    let archive = build_procreate_archive(
        |b| {
            let pts: Vec<super::plist::Value> = (0..=layer_core::MAX_NATURAL_CURVE_KNOTS)
                .map(|i| {
                    let x = i as f64 / layer_core::MAX_NATURAL_CURVE_KNOTS as f64;
                    let y = (x * x).clamp(0.0, 1.0);
                    b.string(&format!("{{{{{x:.6}, {y:.6}}}}}"))
                })
                .collect();
            let pts_arr = b.array(pts);
            let graph = b.object(&["SilicaCurve"], vec![("points", pts_arr)]);
            vec![("name", b.string("TooMany")), ("dynamicsPressureOverall", graph)]
        },
        100_000,
    );
    let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
    let err = read_brush_file(
        &mut Cursor::new(&zip),
        "too-many.brush",
        None,
        &mut BrushJobBudget::for_process(),
        &AtomicBool::new(false),
    )
    .unwrap_err();
    assert_eq!(err, BrushImportRefusal::DamagedFile);

    let braced_archive = build_procreate_archive(
        |b| {
            let pts = vec![b.string("{{0.0, 0.0}}"), b.string("{{0.5, 0.8}}"), b.string("{{1.0, 1.0}}")];
            let pts_arr = b.array(pts);
            let graph = b.object(&["SilicaCurve"], vec![("points", pts_arr)]);
            vec![("name", b.string("Braced")), ("dynamicsPressureOverall", graph)]
        },
        100_000,
    );
    let braced_zip = build_zip(&[("Brush.archive", &braced_archive, 0, braced_archive.len() as u64)]);
    let braced = read_procreate(
        &mut Cursor::new(&braced_zip),
        "braced.brush",
        &mut BrushJobBudget::for_process(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let expected = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]).sample(0.25);
    assert!((braced.manifest.brushes[0].to_snapshot().unwrap().natural_curve_sample(layer_core::ResponseChannel::PressureOverall, 0.25) - expected).abs() < 1e-6);
}

#[test]
fn natural_curve_tables_cache_reuse_channels_and_evaluate_three_point_spline_across_edit_and_shared_revert() {
    use layer_core::ResponseChannel::{PressureOverall, PressureSize};
    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let overall_pts = &[(0.0, 0.0), (0.5, 0.2), (1.0, 1.0)];
    let size_pts = &[(0.0, 0.0), (0.25, 0.9), (1.0, 1.0)];
    let brush = procreate_brush_with_curves(
        vec![("dynamicsPressureSize", 1.0), ("minSize", 0.0), ("maxSize", 1.0), ("paintSize", 1.0)],
        &[("dynamicsPressureOverall", overall_pts), ("dynamicsPressureSizeCurve", size_pts)],
        &[],
    );
    let id = layer_ui::OWN_BRUSH_FIRST;
    let saved = serde_json::json!({"version": 1, "tools": {"brushes": {id.to_string(): {
        "base": brush.base_preset().unwrap() as u32, "name": brush.name,
        "settings": brush.settings, "curves": brush.curves, "tip": brush.tip, "options": brush.options,
        "uid": brush.uid, "generation": 1
    }}}});
    let mut state = layer_ui::EditingState::restore(&saved.to_string(), &loc);

    let first = state.tools.brush(id).unwrap();
    let second = state.tools.brush(id).unwrap();
    assert!(std::sync::Arc::ptr_eq(first.natural_curves.as_ref().unwrap(), second.natural_curves.as_ref().unwrap()));

    let natural_size_at_half = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]]).sample(0.5);
    let hermite_size_at_half = layer_core::curve_value(&[[0.0, 0.0], [0.25, 0.9], [1.0, 1.0]], 0.5);
    assert!((natural_size_at_half - hermite_size_at_half).abs() > 0.04);
    assert!((first.natural_curve_sample(PressureSize, 0.5) - natural_size_at_half).abs() < 1e-6);
    let composed_before = first.natural_curves.as_ref().unwrap().sample_with_overall(PressureSize, 0.5);
    let dab_before = eval_contacts(&first, 0.5);
    assert!((dab_before[0].radii[0] * 2.0 - first.resolved_diameter() * composed_before).abs() < 0.25);

    let edited_pts = vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]];
    state.tools.curves.entry(id).or_default().insert(
        layer_ui::BrushCurveKey::Setting("size@pressure"),
        layer_ui::CurveChoice::Points(edited_pts.clone()),
    );
    let after_edit = state.tools.brush(id).unwrap();
    let c_before = first.natural_curves.as_ref().unwrap();
    let c_edit = after_edit.natural_curves.as_ref().unwrap();
    assert!(c_edit.table(PressureOverall).unwrap().shares_storage_with(c_before.table(PressureOverall).unwrap()));
    assert!(!c_edit.table(PressureSize).unwrap().shares_storage_with(c_before.table(PressureSize).unwrap()));
    let expected_edit = c_edit.sample_with_overall(PressureSize, 0.25);
    let dab_edit = eval_contacts(&after_edit, 0.25);
    assert!((dab_edit[0].radii[0] * 2.0 - after_edit.resolved_diameter() * expected_edit).abs() < 0.25);

    state.tools.curves.entry(id).or_default().insert(
        layer_ui::BrushCurveKey::Setting("size@pressure"),
        layer_ui::CurveChoice::Shared,
    );
    let after_shared = state.tools.brush(id).unwrap();
    let c_shared = after_shared.natural_curves.as_ref().unwrap();
    assert!(c_shared.table(PressureSize).is_none());
    assert!(c_shared.table(PressureOverall).unwrap().shares_storage_with(c_before.table(PressureOverall).unwrap()));
    let expected_overall = layer_core::NaturalCurveTable::from_knots(&[[0.0, 0.0], [0.5, 0.2], [1.0, 1.0]]).sample(0.5);
    let shared_mapping = after_shared.mappings.iter().find(|m| m.target == layer_core::BrushTarget::Diameter && m.sensor == layer_core::BrushSensor::Pressure).unwrap();
    assert!((shared_mapping.curve.sample(0.5) - expected_overall).abs() < 0.02);
    let dab_shared = eval_contacts(&after_shared, 0.5);
    assert!((dab_shared[0].radii[0] * 2.0 - after_shared.resolved_diameter() * expected_overall).abs() < 0.25);
}

fn make_effector_full(
    header_size: u32,
    on: u32,
    least: [u32; 4],
    tilt_max: u32,
    pressure: &[(f64, f64)],
    tilt: &[(f64, f64)],
) -> Vec<u8> {
    let encode_curve = |pts: &[(f64, f64)]| {
        let mut c = Vec::new();
        if !pts.is_empty() {
            for v in [12u32, pts.len() as u32, 16] { c.extend(v.to_be_bytes()); }
            for &(x, y) in pts { c.extend(x.to_be_bytes()); c.extend(y.to_be_bytes()); }
        }
        c
    };
    let (p_bytes, t_bytes) = (encode_curve(pressure), encode_curve(tilt));
    let mut out = Vec::new();
    for v in [header_size, 0x1f0, on, least[0], least[1], least[2], least[3], 0, p_bytes.len() as u32, t_bytes.len() as u32] {
        out.extend(v.to_be_bytes());
    }
    if header_size >= 44 { out.extend(tilt_max.to_be_bytes()); }
    if header_size >= 48 { out.extend(0u32.to_be_bytes()); }
    out.extend(p_bytes);
    out.extend(t_bytes);
    out
}

#[test]
fn clip_studio_tilt_runs_over_ninety_degrees_with_maximum_curves_and_targets() {
    let straight = [(0.0, 0.0), (1.0, 1.0)];
    let shading = [(0.0, 1.0), (0.245, 0.427), (0.527, 0.0), (1.0, 0.0)];
    let arched = [(0.0, 0.0), (0.5, 1.0), (0.8, 1.0), (1.0, 0.5)];
    let flat_max = [(0.0, 1.0), (1.0, 1.0)];
    let heavy_tilt = [(0.0, 1.0), (0.5, 1.0), (0.8, 0.0), (1.0, 0.0)];

    let probe = |brush: &layer_core::BrushSnapshot, pressure: f32, lean_deg: f32| -> layer_render::Dab {
        stroke_dabs(brush, vec![layer_core::StrokePoint {
            position: layer_core::Point { x: 64.0, y: 64.0 },
            pressure,
            tilt: [lean_deg.to_radians(), 0.0],
            twist: 0.0,
            elapsed_micros: 0,
        }])[0]
    };
    let round_trip = |read: &ReadBrushArchive, idx: usize| -> (layer_core::BrushSnapshot, layer_core::BrushSnapshot) {
        let packed = &read.imported.pack.brushes[idx];
        let direct = packed.painted().unwrap();
        let raw = packed.recipe.read(&packed.name).unwrap();
        let written = layer_core::recipe::write(&raw);
        let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("tilt recipe did not validate: {written}");
        };
        let compiled = layer_core::recipe::compile(&reopened, &|kind, name| match kind {
            layer_core::recipe::PictureUse::Tip | layer_core::recipe::PictureUse::ColoredTip(_) => Some(layer_core::AssetId::from(format!("tip:{name}").as_str())),
            layer_core::recipe::PictureUse::Texture | layer_core::recipe::PictureUse::ColoredTexture(_) => Some(layer_core::AssetId::from(format!("paper:{name}").as_str())),
            layer_core::recipe::PictureUse::Original | layer_core::recipe::PictureUse::Opaque => None,
        }).unwrap().brush;
        (direct, compiled)
    };

    let flipped_curve = |pts: &[(f64, f64)]| -> Vec<[f32; 2]> {
        let mut flipped: Vec<[f32; 2]> = pts.iter().map(|&(x, y)| [1.0 - x as f32, y as f32]).collect();
        flipped.sort_by(|a, b| a[0].total_cmp(&b[0]));
        flipped
    };
    let shade_at = |lean: f32| 25.0 * (1.0 + 3.0 * layer_core::curve_value(&flipped_curve(&shading), lean / 90.0));
    let arched_at = |lean: f32| (80.0 * layer_core::curve_value(&flipped_curve(&arched), lean / 90.0)).max(0.01);
    let size_cases = [
        ("F07", 18.0, 44, 0x20, [0, 0, 0, 0], 100, &[][..], &straight[..], [18.0, 14.0, 10.0, 6.0, 0.01]),
        ("F08", 18.0, 44, 0x20, [0, 0, 0, 0], 200, &[], &straight, [36.0, 28.0, 20.0, 12.0, 0.01]),
        ("F09", 18.0, 44, 0x20, [0, 0, 0, 0], 400, &[], &straight, [72.0, 56.0, 40.0, 24.0, 0.01]),
        ("F10", 18.0, 44, 0x20, [0, 100, 0, 0], 400, &[], &straight, [72.0, 60.0, 48.0, 36.0, 18.0]),
        ("Hdr40", 18.0, 40, 0x20, [0, 0, 0, 0], 999, &[], &straight, [18.0, 14.0, 10.0, 6.0, 0.01]),
        ("Shade", 25.0, 44, 0x20, [0, 100, 0, 0], 400, &[], &shading, [25.0, 25.0, 25.0, shade_at(60.0), 100.0]),
        ("Arched", 80.0, 40, 0x20, [0, 0, 0, 0], 100, &[], &arched, [40.0, 80.0, 80.0, arched_at(60.0), 0.01]),
        ("Flat48", 18.0, 48, 0x20, [0, 0, 0, 0], 400, &[], &flat_max, [72.0, 72.0, 72.0, 72.0, 72.0]),
    ];
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", size_cases.iter().enumerate().map(|(i, c)| vec![SqlValue::Text(c.0.into()), SqlValue::Int(i as i64 + 1)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB)",
            size_cases.iter().enumerate().map(|(i, c)| vec![
                SqlValue::Int(i as i64 + 1), SqlValue::Real(c.1),
                SqlValue::Blob(make_effector_full(c.2, c.3, c.4, c.5, c.6, c.7)),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "tilt-sizes.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let leans = [0.0f32, 20.0, 40.0, 60.0, 90.0];
    for (idx, case) in size_cases.iter().enumerate() {
        let (direct, reopened) = round_trip(&read, idx);
        assert_eq!(direct.diameter, case.1 as f32, "{}", case.0);
        assert_eq!(reopened.diameter, case.1 as f32, "{}", case.0);
        for (lean, expected) in leans.into_iter().zip(case.8) {
            let w_direct = probe(&direct, 1.0, lean).radii[0] * 2.0;
            let w_reopen = probe(&reopened, 1.0, lean).radii[0] * 2.0;
            assert!((w_direct - w_reopen).abs() < 1e-3, "{} at {lean}°: {w_direct} vs {w_reopen}", case.0);
            assert!((w_direct - expected).abs() <= 0.05, "{} at {lean}°: got {w_direct}, expected {expected}", case.0);
        }
    }

    let mix_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![
            vec![SqlValue::Text("PressureTilt".into()), SqlValue::Int(1)],
            vec![SqlValue::Text("RandomTilt".into()), SqlValue::Int(2)],
        ]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(20.0), SqlValue::Blob(make_effector_full(44, 0x30, [0, 100, 0, 0], 400, &straight, &straight))],
                vec![SqlValue::Int(2), SqlValue::Real(20.0), SqlValue::Blob(make_effector_full(44, 0xa0, [0, 100, 0, 50], 400, &[], &straight))],
            ],
        ),
    ]);
    let mix_read = read_sut(&mix_db, "tilt-mix.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let (_, pt_brush) = round_trip(&mix_read, 0);
    for (p, lean, expected) in [(1.0, 0.0, 80.0), (0.5, 0.0, 40.0), (1.0, 90.0, 20.0), (0.5, 90.0, 10.0)] {
        let w = probe(&pt_brush, p, lean).radii[0] * 2.0;
        assert!((w - expected).abs() < 0.05, "pressure {p}, lean {lean}°: got {w}, expected {expected}");
    }
    let (_, rt_brush) = round_trip(&mix_read, 1);
    let mut rt_gen = layer_engine::DabGenerator::new(layer_core::color::RgbSpace::Srgb);
    rt_gen.reset_for_stroke(layer_core::StrokeId(2), &rt_brush);
    let mut rt_dabs = Vec::new();
    for i in 0..8 {
        rt_gen.append(layer_core::StrokePoint { position: layer_core::Point { x: 20.0 + i as f32 * 40.0, y: 64.0 }, pressure: 1.0, tilt: [0.0, 0.0], twist: 0.0, elapsed_micros: i * 10_000 }, &rt_brush, &mut rt_dabs);
    }
    let rt_widths: Vec<f32> = rt_dabs.iter().map(|d| d.radii[0] * 2.0).collect();
    assert!(rt_widths.iter().all(|&w| (39.9..=80.1).contains(&w)), "{rt_widths:?}");
    assert!(rt_widths.iter().copied().fold(f32::INFINITY, f32::min) < rt_widths.iter().copied().fold(0.0, f32::max) - 1.0);

    let tex_png = layer_core::tip_masks::encode_tip_png(16, 16, &[128u8; 256]).unwrap();
    let tex_tar = make_tar(&[("thumbnail/thumbnail.png", &tex_png)]);
    let mut tex_blob = vec![0u8; 6];
    tex_blob.extend(utf16le("0:data:tex-tilt"));
    tex_blob.extend([0, 0]);
    let target_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Thick20", "Thick100", "FlowOp", "MixCountSpace", "TexPlot", "TexWhole"].iter().enumerate().map(|(i, n)| vec![SqlValue::Text((*n).into()), SqlValue::Int(i as i64 + 1)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushThickness REAL, BrushVerticalThicknes INTEGER, BrushFlow REAL, Opacity REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushSpraySizeUnit INTEGER, BrushSprayDensity INTEGER, BrushUseWatercolor INTEGER, BrushMixColor REAL, BrushMixAlpha REAL, BrushMixColorExtension REAL, TextureImage BLOB, TextureCompositeMode INTEGER, TextureDensity REAL, TextureForPlot INTEGER, BrushThicknessEffector BLOB, BrushFlowEffector BLOB, BrushOpacityEffector BLOB, BrushIntervalEffector BLOB, BrushSprayDensityEffector BLOB, BrushMixAlphaEffector BLOB, TextureDensityEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(20.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 100, 0, 0], 764, &[], &heavy_tilt)), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null],
                vec![SqlValue::Int(2), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 50, 0, 0], 400, &[], &straight)), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null],
                vec![SqlValue::Int(3), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x30, [0, 50, 0, 0], 400, &straight, &straight)), SqlValue::Blob(make_effector_full(44, 0x20, [0, 20, 0, 0], 200, &[], &straight)), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null],
                vec![SqlValue::Int(4), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Real(25.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Int(1), SqlValue::Real(80.0), SqlValue::Real(60.0), SqlValue::Real(50.0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 50, 0, 0], 200, &[], &straight)), SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 25, 0, 0], 200, &[], &straight)), SqlValue::Null],
                vec![SqlValue::Int(5), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(1), SqlValue::Real(10.0), SqlValue::Int(0), SqlValue::Int(4), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(tex_blob.clone()), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 50, 0, 0], 200, &[], &straight)), SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x30, [24, 100, 0, 0], 1000, &straight, &shading))],
                vec![SqlValue::Int(6), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Real(100.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(tex_blob), SqlValue::Int(1), SqlValue::Real(100.0), SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Blob(make_effector_full(44, 0x20, [0, 50, 0, 0], 200, &[], &straight))],
            ],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:tex-tilt".into()), SqlValue::Blob(tex_tar)]]),
    ]);
    let target_read = read_sut(&target_db, "tilt-targets.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let (_, thick20) = round_trip(&target_read, 0);
    let r20_up = probe(&thick20, 1.0, 0.0);
    let r20_flat = probe(&thick20, 1.0, 90.0);
    assert!((r20_up.radii[1] / r20_up.radii[0] - 0.20).abs() < 0.01);
    assert!((r20_flat.radii[1] / r20_flat.radii[0] - 1.0).abs() < 0.01);
    assert!(r20_flat.radii[1] <= r20_flat.radii[0] + 1e-4);

    let (_, thick100) = round_trip(&target_read, 1);
    let r100_up = probe(&thick100, 1.0, 0.0);
    let r100_flat = probe(&thick100, 1.0, 90.0);
    assert!((r100_up.radii[1] / r100_up.radii[0] - 1.0).abs() < 0.01);
    assert!((r100_flat.radii[1] / r100_flat.radii[0] - 0.50).abs() < 0.01);

    let (_, flow_op) = round_trip(&target_read, 2);
    let fo_up = probe(&flow_op, 1.0, 0.0);
    let fo_mid = probe(&flow_op, 0.5, 0.0);
    let fo_flat = probe(&flow_op, 1.0, 90.0);
    let fo_flat_half = probe(&flow_op, 0.5, 90.0);
    assert!((fo_up.flow - 1.0).abs() < 1e-4 && (fo_mid.flow - 1.0).abs() < 1e-4);
    assert!((fo_flat.flow - 0.5).abs() < 1e-4 && (fo_flat_half.flow - 0.25).abs() < 1e-4);
    assert!((fo_up.color_rgba_linear[3] - 1.0).abs() < 1e-4 && (fo_flat.color_rgba_linear[3] - 0.2).abs() < 1e-4);

    let (_, mix_cs) = round_trip(&target_read, 3);
    assert!(probe(&mix_cs, 1.0, 0.0).material[2] > probe(&mix_cs, 1.0, 90.0).material[2]);
    assert!(mix_cs.mappings.iter().any(|m| m.target == layer_core::BrushTarget::Spacing && m.sensor == layer_core::BrushSensor::TiltMagnitude));

    let (_, tex_plot) = round_trip(&target_read, 4);
    let tp_up = probe(&tex_plot, 0.0, 0.0);
    let tp_flat = probe(&tex_plot, 0.0, 90.0);
    assert!((tp_up.material[0] - 0.24).abs() < 0.01 && (tp_flat.material[0] - 1.0).abs() < 1e-4);
    assert!(tex_plot.mappings.iter().any(|m| m.target == layer_core::BrushTarget::Count && m.sensor == layer_core::BrushSensor::TiltMagnitude));

    let (_, tex_whole) = round_trip(&target_read, 5);
    assert!(!tex_whole.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainDepth && m.sensor == layer_core::BrushSensor::TiltMagnitude));
}

#[test]
fn clip_studio_continuous_plot_emits_at_rest_except_on_tapered_brushes() {
    let pressure_size = SqlValue::Blob(make_effector(0x10, [0, 0, 0, 0], &[(0.0, 0.0), (1.0, 1.0)]));
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["On", "Off", "Missing", "Tapered"].iter().enumerate().map(|(i, n)| vec![SqlValue::Text((*n).into()), SqlValue::Int(i as i64 + 1)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushFlow REAL, BrushContinuousPlot INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL, BrushSizeEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(50.0), SqlValue::Int(1), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Real(0.0), SqlValue::Null],
                vec![SqlValue::Int(2), SqlValue::Real(40.0), SqlValue::Real(50.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Real(0.0), SqlValue::Null],
                vec![SqlValue::Int(3), SqlValue::Real(40.0), SqlValue::Real(50.0), SqlValue::Null, SqlValue::Int(0), SqlValue::Int(0), SqlValue::Real(0.0), SqlValue::Null],
                vec![SqlValue::Int(4), SqlValue::Real(40.0), SqlValue::Real(50.0), SqlValue::Int(1), SqlValue::Int(1), SqlValue::Int(0), SqlValue::Real(20.0), pressure_size],
            ],
        ),
    ]);
    let read = read_sut(&db, "rest.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let compiled = |idx: usize| -> layer_core::BrushSnapshot {
        let packed = &read.imported.pack.brushes[idx];
        let raw = packed.recipe.read(&packed.name).unwrap();
        let written = layer_core::recipe::write(&raw);
        let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("continuous plot recipe did not validate: {written}");
        };
        layer_core::recipe::compile(&reopened, &|_, _| None).unwrap().brush
    };
    let [on, off, missing, tapered] = [0, 1, 2, 3].map(compiled);
    assert_eq!((on.path.continuous_rate_hz, off.path.continuous_rate_hz, missing.path.continuous_rate_hz, tapered.path.continuous_rate_hz), (100.0, 0.0, 0.0, 100.0));
    assert_eq!(tapered.taper.mode, TaperMode::Fixed);

    let hold_stamps = |brush: &layer_core::BrushSnapshot, hold_micros: u32| -> usize {
        stroke_dabs(brush, [0, hold_micros].into_iter().map(|elapsed_micros| layer_core::StrokePoint {
            position: layer_core::Point { x: 64.0, y: 64.0 },
            pressure: 1.0,
            tilt: [0.0; 2],
            twist: 0.0,
            elapsed_micros,
        }).collect()).len()
    };

    assert_eq!(hold_stamps(&on, 60_000), 1);
    assert_eq!(hold_stamps(&on, 1_000_000), 91);
    assert_eq!(hold_stamps(&off, 1_000_000), 1);
    assert_eq!(hold_stamps(&missing, 1_000_000), 1);
    assert_eq!(hold_stamps(&tapered, 1_000_000), 1);
}

#[test]
fn flat_tips_keep_base_roundness_at_full_input_and_clamp_at_two_percent() {
    let straight = [(0.0, 0.0), (1.0, 1.0)];
    let heavy_tilt = [(0.0, 1.0), (0.5, 1.0), (0.8, 0.0), (1.0, 0.0)];

    let probe_roundness = |brush: &layer_core::BrushSnapshot, pressure: f32, lean_deg: f32, move_step: Option<(f32, u32)>| -> f32 {
        let pt = |x: f32, elapsed_micros: u32| layer_core::StrokePoint {
            position: layer_core::Point { x, y: 64.0 },
            pressure,
            tilt: [lean_deg.to_radians(), 0.0],
            twist: 0.0,
            elapsed_micros,
        };
        let mut points = vec![pt(64.0, 0)];
        if let Some((dx, dt)) = move_step {
            points.extend((1..=6).map(|k| pt(64.0 + dx * k as f32, dt * k)));
        }
        let dabs = stroke_dabs(brush, points);
        let dab = dabs.last().expect("at least one dab");
        dab.radii[1] / dab.radii[0]
    };
    let round_trip = |packed: &layer_ui::brush_pack::PackedBrush| -> layer_core::BrushSnapshot {
        let raw = packed.recipe.read(&packed.name).unwrap();
        let written = layer_core::recipe::write(&raw);
        let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("roundness recipe did not validate: {written}");
        };
        layer_core::recipe::compile(&reopened, &|_, _| None).unwrap().brush
    };

    let sut_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Flat20", "Full100", "FivePS", "FiveSP", "Flat20Tilt"].iter().enumerate().map(|(i, n)| vec![SqlValue::Text((*n).into()), SqlValue::Int(i as i64 + 1)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushThickness REAL, BrushVerticalThicknes INTEGER, BrushThicknessEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(20.0), SqlValue::Int(1), SqlValue::Blob(make_effector_full(44, 0x10, [1, 0, 0, 0], 100, &straight, &[]))],
                vec![SqlValue::Int(2), SqlValue::Real(40.0), SqlValue::Real(100.0), SqlValue::Int(1), SqlValue::Blob(make_effector_full(44, 0x10, [0, 0, 0, 0], 100, &straight, &[]))],
                vec![SqlValue::Int(3), SqlValue::Real(40.0), SqlValue::Real(5.0), SqlValue::Int(1), SqlValue::Blob(make_effector_full(44, 0x50, [0, 0, 50, 0], 100, &straight, &[]))],
                vec![SqlValue::Int(4), SqlValue::Real(40.0), SqlValue::Real(5.0), SqlValue::Int(1), SqlValue::Blob(make_effector_full(44, 0x50, [50, 0, 0, 0], 100, &straight, &[]))],
                vec![SqlValue::Int(5), SqlValue::Real(40.0), SqlValue::Real(20.0), SqlValue::Int(1), SqlValue::Blob(make_effector_full(44, 0x30, [1, 100, 0, 0], 764, &straight, &heavy_tilt))],
            ],
        ),
    ]);
    let sut_read = read_sut(&sut_db, "flat-roundness.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let pressures = [0.0f32, 0.25, 0.5, 1.0];

    let flat20 = round_trip(&sut_read.imported.pack.brushes[0]);
    for (p, expected) in pressures.into_iter().zip([0.02, 0.0515, 0.101, 0.20]) {
        let got = probe_roundness(&flat20, p, 0.0, None);
        assert!((got - expected).abs() < 1e-3, "CSP Flat20 p={p}: got {got}, expected {expected}");
    }

    let full100 = round_trip(&sut_read.imported.pack.brushes[1]);
    for (p, expected) in pressures.into_iter().zip([0.02, 0.25, 0.50, 1.00]) {
        let got = probe_roundness(&full100, p, 0.0, None);
        assert!((got - expected).abs() < 1e-3, "CSP Full100 p={p}: got {got}, expected {expected}");
    }

    let five_ps = round_trip(&sut_read.imported.pack.brushes[2]);
    let five_sp = round_trip(&sut_read.imported.pack.brushes[3]);
    for (p, slow_expected, fast_expected) in [
        (0.0, 0.02, 0.02),
        (0.25, 0.02, 0.02),
        (0.5, 0.025, 0.02),
        (1.0, 0.05, 0.025),
    ] {
        let slow = probe_roundness(&five_ps, p, 0.0, Some((1.0, 1_000_000)));
        let fast = probe_roundness(&five_ps, p, 0.0, Some((200.0, 10_000)));
        assert!((slow - slow_expected).abs() < 1e-3, "CSP FivePS slow p={p}: got {slow}, expected {slow_expected}");
        assert!((fast - fast_expected).abs() < 1e-3, "CSP FivePS fast p={p}: got {fast}, expected {fast_expected}");
    }
    for (p, slow_expected, fast_expected) in [
        (0.0, 0.025, 0.02),
        (0.25, 0.03125, 0.02),
        (0.5, 0.0375, 0.02),
        (1.0, 0.05, 0.02),
    ] {
        let slow = probe_roundness(&five_sp, p, 0.0, Some((1.0, 1_000_000)));
        let fast = probe_roundness(&five_sp, p, 0.0, Some((200.0, 10_000)));
        assert!((slow - slow_expected).abs() < 1e-3, "CSP FiveSP slow p={p}: got {slow}, expected {slow_expected}");
        assert!((fast - fast_expected).abs() < 1e-3, "CSP FiveSP fast p={p}: got {fast}, expected {fast_expected}");
    }

    let flat20_tilt = round_trip(&sut_read.imported.pack.brushes[4]);
    for (p, upright, tilted) in [
        (0.0, 0.02, 0.02),
        (0.25, 0.0515, 0.2575),
        (0.5, 0.101, 0.505),
        (1.0, 0.20, 1.00),
    ] {
        let up = probe_roundness(&flat20_tilt, p, 0.0, None);
        let flat = probe_roundness(&flat20_tilt, p, 90.0, None);
        assert!((up - upright).abs() < 2e-3, "CSP Flat20Tilt upright p={p}: got {up}, expected {upright}");
        assert!((flat - tilted).abs() < 5e-3, "CSP Flat20Tilt tilted p={p}: got {flat}, expected {tilted}");
    }

    let abr_preset = |name: &str, rndn: f64, least: f64, jitter: f64| Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(
            Descriptor::new("computedBrush")
                .with("Dmtr", unit_f(b"#Pxl", 40.0))
                .with("Hrdn", unit_f(b"#Prc", 100.0))
                .with("Rndn", unit_f(b"#Prc", rndn))
                .with("Spcn", unit_f(b"#Prc", 25.0)),
        ))
        .with("useTipDynamics", Value::Boolean(true))
        .with("minimumRoundness", unit_f(b"#Prc", least))
        .with("roundnessDynamics", brvr(2, jitter, least));
    let abr_read = read_photoshop(&[
        abr_preset("Abr20", 20.0, 1.0, 0.0),
        abr_preset("Abr100", 100.0, 0.0, 0.0),
        abr_preset("Abr5Two", 5.0, 20.0, 50.0),
    ]);
    let abr20 = round_trip(&abr_read.imported.pack.brushes[0]);
    for (p, expected) in pressures.into_iter().zip([0.02, 0.0515, 0.101, 0.20]) {
        let got = probe_roundness(&abr20, p, 0.0, None);
        assert!((got - expected).abs() < 1e-3, "ABR20 p={p}: got {got}, expected {expected}");
    }
    let abr100 = round_trip(&abr_read.imported.pack.brushes[1]);
    for (p, expected) in pressures.into_iter().zip([0.02, 0.25, 0.50, 1.00]) {
        let got = probe_roundness(&abr100, p, 0.0, None);
        assert!((got - expected).abs() < 1e-3, "ABR100 p={p}: got {got}, expected {expected}");
    }
    let abr5 = round_trip(&abr_read.imported.pack.brushes[2]);
    for p in pressures {
        let mut generator = layer_engine::DabGenerator::new(layer_core::color::RgbSpace::Srgb);
        generator.reset_for_stroke(layer_core::StrokeId(3), &abr5);
        let mut dabs = Vec::new();
        for i in 0..16 {
            generator.append(
                layer_core::StrokePoint {
                    position: layer_core::Point { x: 20.0 + i as f32 * 30.0, y: 64.0 },
                    pressure: p,
                    tilt: [0.0; 2],
                    twist: 0.0,
                    elapsed_micros: i * 10_000,
                },
                &abr5,
                &mut dabs,
            );
        }
        let share_p = 0.20 + 0.80 * p;
        let lo = (0.05 * share_p * 0.50).max(0.02);
        let hi = (0.05 * share_p).max(0.02);
        let rounds: Vec<f32> = dabs.iter().map(|d| d.radii[1] / d.radii[0]).collect();
        assert!(rounds.iter().all(|&r| r >= lo - 1e-3 && r <= hi + 1e-3), "ABR5Two p={p}: {rounds:?} not in [{lo}, {hi}]");
        if p == 1.0 {
            let min_r = rounds.iter().copied().fold(f32::INFINITY, f32::min);
            let max_r = rounds.iter().copied().fold(0.0, f32::max);
            assert!(max_r - min_r > 0.01, "ABR5Two p=1 random variation collapsed: {rounds:?}");
        }
    }
}

fn distinct_tables(set: &layer_core::CompiledCurveSet) -> usize {
    use layer_core::ResponseChannel::*;
    const ALL: [layer_core::ResponseChannel; layer_core::ResponseChannel::COUNT] = [
        PressureOverall, PressureSize, PressureOpacity, PlotJitter, PlotJitterLongitudinal, StampCount,
        StampCountJitter, SizeJitter, OpacityJitter, ShapeScatter, ShapeRoundnessVerticalJitter,
        ShapeRoundnessHorizontalJitter, GrainMovement, GrainScale, GrainZoom, GrainDepth, GrainDepthJitter,
        Grade, Blur, BlurJitter, Wetness, Hue, Saturation, Brightness, SecondaryColor, HueJitter,
        SaturationJitter, LightnessJitter, DarknessJitter, SecondaryColorJitter, TransferModulation, Bleed,
        ShapeRoundness, Dilution, Charge, Attack, WetPull, SmudgePull, PlotSpacingJitter,
    ];
    let mut seen: Vec<&layer_core::NaturalCurveTable> = Vec::new();
    for ch in ALL {
        if let Some(table) = set.table(ch) && !seen.iter().any(|other| table.shares_storage_with(other)) {
            seen.push(table);
        }
    }
    seen.len()
}

fn adjust_grain_oracle(raw: f32, brightness: f32, contrast: f32, invert: bool) -> f32 {
    let sample = if invert { 1.0 - raw } else { raw };
    let slope = if contrast > 0.0 { 1.0 / (1.0 - 0.9 * contrast).max(0.05) } else { 1.0 + contrast };
    ((sample - 0.5) * slope + 0.5 + brightness).clamp(0.0, 1.0)
}

fn apply_grain_oracle(tip: f32, g: f32, depth: f32, mode: GrainBlendMode) -> f32 {
    if tip <= 0.0 { return 0.0; }
    let d = depth.clamp(0.0, 1.0);
    if d <= 0.0 { return tip; }
    let mix = |z: f32| (tip + (z - tip) * d).clamp(0.0, 1.0);
    match mode {
        GrainBlendMode::Multiply => tip * (1.0 - d * (1.0 - g)),
        GrainBlendMode::Subtract => (tip - (1.0 - g) * d).clamp(0.0, 1.0),
        GrainBlendMode::Height => (tip * (1.0 + 4.0 * d) - (1.0 - g) * (4.0 * d)).clamp(0.0, 1.0),
        GrainBlendMode::Compare => (tip * (1.0 + 2.0 * d) - (1.0 - g) * d).clamp(0.0, 1.0),
        GrainBlendMode::Outline => {
            let edge = d * (1.0 - (2.0 * tip - 1.0).abs()).clamp(0.0, 1.0);
            (tip + (tip * g - tip) * edge).clamp(0.0, 1.0)
        }
        GrainBlendMode::Burn => mix(if tip >= 1.0 { 1.0 } else if g > 1.0 - tip { 1.0 - (1.0 - tip) / g } else { 0.0 }),
        GrainBlendMode::Dodge => mix(if 1.0 - g > tip { tip / (1.0 - g) } else { 1.0 }),
        GrainBlendMode::Overlay => mix(if tip < 0.5 { 2.0 * tip * g } else { 1.0 - 2.0 * (1.0 - tip) * (1.0 - g) }),
        GrainBlendMode::Darken => mix(tip.min(g)),
        GrainBlendMode::HardMix => mix(if tip + g >= 1.0 { 1.0 } else { 0.0 }),
        other => panic!("unexpected grain mode {other:?}"),
    }
}

fn painted_with_grain(snap: &layer_core::BrushSnapshot, tip: f32, g: f32) -> f32 {
    let textured = match &snap.grain {
        Some(grain) => apply_grain_oracle(tip, adjust_grain_oracle(g, grain.brightness, grain.contrast, grain.invert), grain.depth, grain.mode),
        None => tip,
    };
    (textured * snap.flow).clamp(0.0, 1.0)
}

fn csp_texture_law(code: i64, density: f32, levels: (f32, f32, bool), emphasize: bool, mixing_whole: bool, tip: f32, g: f32) -> f32 {
    let (brightness_pct, contrast_pct, inverted) = levels;
    let code = if (0..=9).contains(&code) { code } else { 0 };
    let (b, c, d) = (brightness_pct / 100.0, contrast_pct / 100.0, density.clamp(0.0, 1.0));
    let mut gp = if c <= -1.0 {
        0.5
    } else if c >= 1.0 {
        let mid = 0.5 + 0.5 * b;
        if g < mid { 0.0 } else if g > mid { 1.0 } else { 0.5 }
    } else {
        let slope = if c < 0.0 { 1.0 + c } else { 1.0 / (1.0 - c) };
        ((g - 0.5 - 0.5 * b) * slope + 0.5).clamp(0.0, 1.0)
    };
    if mixing_whole && matches!(code, 4 | 9) { return tip; }
    if emphasize && matches!(code, 0..=4) {
        let steep = (0.75 + 10.0 * d * (gp - 0.75)).clamp(0.0, 1.0);
        let q = if inverted { 1.0 - steep } else { steep };
        let factor = q + if inverted { 0.75 } else { 0.25 };
        return match code {
            0 => (tip * if mixing_whole { factor.min(1.0) } else { factor }).clamp(0.0, 1.0),
            4 if !mixing_whole => if tip >= 0.4 { (tip * q).clamp(0.0, 1.0) } else { 0.0 },
            _ => (tip * q).clamp(0.0, 1.0),
        };
    }
    if inverted { gp = 1.0 - gp; }
    let h = 1.0 - d * (1.0 - gp);
    if mixing_whole && matches!(code, 1..=3) { return (tip * h).clamp(0.0, 1.0); }
    match code {
        0 => (tip * if mixing_whole { (h + 0.5).min(1.0) } else { h + 0.5 }).clamp(0.0, 1.0),
        1 => (tip * h).clamp(0.0, 1.0),
        2 => (tip + h - 1.0).clamp(0.0, 1.0),
        3 => tip.min(h).clamp(0.0, 1.0),
        4 => (tip * (1.0 + d) - d * (1.0 - gp)).clamp(0.0, 1.0),
        5 => if tip < 0.5 { 2.0 * tip * h } else { 1.0 - 2.0 * (1.0 - tip) * (1.0 - h) }.clamp(0.0, 1.0),
        6 => if 1.0 - h <= 0.0 { 1.0 } else { (tip / (1.0 - h)).clamp(0.0, 1.0) },
        7 => if tip >= 1.0 { 1.0 } else if h <= 0.0 { 0.0 } else { (1.0 - (1.0 - tip) / h).clamp(0.0, 1.0) },
        8 => (2.0 * tip + h - 1.0).clamp(0.0, 1.0),
        9 => (10.0 * d * tip - gp).clamp(0.0, 1.0),
        _ => unreachable!(),
    }
}

#[test]
fn clip_studio_textures_follow_clip_studio_laws() {
    let tex_png = layer_core::tip_masks::encode_tip_png(16, 16, &[128u8; 256]).unwrap();
    let tex_tar = make_tar(&[("thumbnail/thumbnail.png", &tex_png)]);
    let mut tex_blob = vec![0u8; 6];
    tex_blob.extend(utf16le("0:data:tex-law"));
    tex_blob.extend([0, 0]);

    let import_spaced = |gap: Option<f64>, code: i64, density_pct: f64, brightness: f64, contrast: f64, inverted: bool, emphasize: bool, mixing_whole: bool, flow_pct: f64, eff: Option<Vec<u8>>| {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Case".into()), SqlValue::Int(1)]]),
            (
                "Variant",
                "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushFlow REAL, BrushUseWatercolor INTEGER, TextureImage BLOB, TextureCompositeMode INTEGER, TextureDensity REAL, TextureBrightness REAL, TextureContrast REAL, TextureReverseDensity INTEGER, TextureStressDensity INTEGER, TextureForPlot INTEGER, TextureDensityEffector BLOB, BrushInterval REAL, BrushAdjustFlowByInterval INTEGER)",
                vec![vec![
                    SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(flow_pct), SqlValue::Int(i64::from(mixing_whole)),
                    SqlValue::Blob(tex_blob.clone()), SqlValue::Int(code), SqlValue::Real(density_pct), SqlValue::Real(brightness),
                    SqlValue::Real(contrast), SqlValue::Int(i64::from(inverted)), SqlValue::Int(i64::from(emphasize)),
                    SqlValue::Int(i64::from(!mixing_whole)), eff.map_or(SqlValue::Null, SqlValue::Blob),
                    gap.map_or(SqlValue::Null, SqlValue::Real), SqlValue::Int(i64::from(gap.is_some())),
                ]],
            ),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:tex-law".into()), SqlValue::Blob(tex_tar.clone())]]),
        ]);
        read_sut(&db, "law.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap()
    };
    let import_case = |code, density_pct, brightness, contrast, inverted, emphasize, mixing_whole, flow_pct, eff| {
        import_spaced(None, code, density_pct, brightness, contrast, inverted, emphasize, mixing_whole, flow_pct, eff)
    };

    let round_trip = |read: &ReadBrushArchive| {
        let packed = &read.imported.pack.brushes[0];
        let recipe = packed.recipe.read(&packed.name).unwrap();
        let written = layer_core::recipe::write(&recipe);
        let layer_core::recipe::Reading::Recipe(read_back) = layer_core::recipe::read(written.as_bytes()) else {
            panic!("texture recipe did not validate: {written}");
        };
        let compiled = layer_core::recipe::compile(&read_back, &|kind, name| match kind {
            layer_core::recipe::PictureUse::Tip | layer_core::recipe::PictureUse::ColoredTip(_) => Some(layer_core::AssetId::from(format!("tip:{name}").as_str())),
            layer_core::recipe::PictureUse::Texture | layer_core::recipe::PictureUse::ColoredTexture(_) => Some(layer_core::AssetId::from(format!("paper:{name}").as_str())),
            layer_core::recipe::PictureUse::Original | layer_core::recipe::PictureUse::Opaque => None,
        }).unwrap().brush;
        (read_back, compiled)
    };

    let densities = [0.08f32, 0.3, 0.74, 1.0];
    let level_sets = [
        ("neutral", 0.0f32, 0.0f32, false),
        ("(-81,61)", -81.0, 61.0, false),
        ("(74,70,inv)", 74.0, 70.0, true),
        ("(-17,100)", -17.0, 100.0, false),
    ];
    let tips = [0.25f32, 0.5, 0.75, 1.0];
    let neutral_dry_limits = [0.26, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 0.01, 0.33];
    let finite_non_em_limits = [0.29, 0.10, 0.10, 0.10, 0.10, 0.10, 0.14, 0.12, 0.10, 0.41];
    let overall_limits = [0.43, 0.43, 0.43, 0.43, 0.43, 0.32, 0.33, 0.53, 0.32, 0.46];

    for code in 0..=9i64 {
        let mut worst_dry_neutral = 0.0f32;
        let mut worst_finite_non_em = 0.0f32;
        let mut worst_all = 0.0f32;
        let mut worst_case = String::new();
        let em_choices: &[bool] = if code <= 4 { &[false, true] } else { &[false] };
        let mw_choices: &[bool] = if matches!(code, 0..=4 | 8 | 9) { &[false, true] } else { &[false] };
        for &(lname, b, c, inv) in &level_sets {
            for &d in &densities {
                for &em in em_choices {
                    for &mw in mw_choices {
                        let read = import_case(code, f64::from(d * 100.0), f64::from(b), f64::from(c), inv, em, mw, 100.0, None);
                        let (recipe, snap) = round_trip(&read);
                        let no_texture = (mw && matches!(code, 4 | 9)) || (code == 0 && !em && d <= 0.5);
                        assert_eq!(recipe.main.texture.is_none(), no_texture, "code={code} {lname} d={d} em={em} mw={mw}");
                        assert_eq!(snap.grain.is_none(), no_texture, "code={code} {lname} d={d} em={em} mw={mw}");
                        let source = recipe.source.as_ref().unwrap();
                        assert!(source.original.images.iter().any(|[id, pic]| id == "0:data:tex-law" && read.imported.pictures.contains_key(pic)));
                        for &tip in &tips {
                            for step in 0..=40 {
                                let g = step as f32 / 40.0;
                                if c >= 100.0 && (g - (0.5 + 0.5 * b / 100.0)).abs() < 0.06 {
                                    continue;
                                }
                                let want = csp_texture_law(code, d, (b, c, inv), em, mw, tip, g);
                                let got = painted_with_grain(&snap, tip, g);
                                let err = (got - want).abs();
                                if lname == "neutral" && !em && !mw {
                                    worst_dry_neutral = worst_dry_neutral.max(err);
                                }
                                if !em && c < 100.0 {
                                    worst_finite_non_em = worst_finite_non_em.max(err);
                                }
                                if err > worst_all {
                                    worst_all = err;
                                    worst_case = format!("code={code} {lname} d={d} em={em} mw={mw} tip={tip} g={g:.3}: got={got:.4} want={want:.4}");
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(worst_dry_neutral <= neutral_dry_limits[code as usize], "code {code} dry neutral err {worst_dry_neutral:.4} > {}", neutral_dry_limits[code as usize]);
        assert!(worst_finite_non_em <= finite_non_em_limits[code as usize], "code {code} finite non-em err {worst_finite_non_em:.4} > {}", finite_non_em_limits[code as usize]);
        assert!(worst_all <= overall_limits[code as usize], "code {code} overall err {worst_all:.4} > {} ({worst_case})", overall_limits[code as usize]);
    }

    let (plain, steep) = ([0.3f32, 0.74, 1.0], [0.07f32, 0.13, 0.2]);
    for (b, inv, em, densities) in [
        (0.0f32, false, false, &plain[..]), (0.0, true, false, &plain[..]), (0.0, false, true, &steep[..]), (0.0, true, true, &steep[..]),
        (-30.0, true, true, &steep[1..]), (30.0, false, true, &steep[1..]),
    ] {
        for &d in densities {
            for flow in [0.24f32, 0.5] {
                let (_, snap) = round_trip(&import_case(0, f64::from(d * 100.0), f64::from(b), 0.0, inv, em, false, f64::from(flow * 100.0), None));
                for step in 0..=40 {
                    let g = step as f32 / 40.0;
                    let (got, want) = (painted_with_grain(&snap, 1.0, g), csp_texture_law(0, d, (b, 0.0, inv), em, false, flow, g));
                    assert!((got - want).abs() <= 0.01, "b={b} inv={inv} em={em} d={d} flow={flow} g={g}: {got} for {want}");
                }
            }
        }
    }

    for (d, inv, em) in [(74.0, false, false), (13.0, false, true), (13.0, true, true)] {
        let (_, thinned) = round_trip(&import_spaced(Some(10.0), 0, d, 0.0, 0.0, inv, em, false, 100.0, None));
        for step in 0..=40 {
            let g = step as f32 / 40.0;
            let (got, want) = (painted_with_grain(&thinned, 1.0, g), csp_texture_law(0, d as f32 / 100.0, (0.0, 0.0, inv), em, false, 0.3, g));
            assert!((got - want).abs() <= 0.01, "a gap of 10 % with d={d} inv={inv} em={em} g={g}: {got} for {want}");
        }
    }

    let unknown_low = import_case(99, 30.0, 0.0, 0.0, false, false, false, 100.0, None);
    let (unknown_recipe, unknown_snap) = round_trip(&unknown_low);
    assert!(unknown_recipe.main.texture.is_none() && unknown_snap.grain.is_none());
    assert!(unknown_recipe.source.as_ref().unwrap().original.images.iter().any(|[id, pic]| id == "0:data:tex-law" && unknown_low.imported.pictures.contains_key(pic)));

    let (_, dodge) = round_trip(&import_case(6, 100.0, 0.0, 0.0, false, false, false, 100.0, None));
    let (_, burn) = round_trip(&import_case(7, 100.0, 0.0, 0.0, false, false, false, 100.0, None));
    assert_eq!(dodge.grain.as_ref().unwrap().mode, GrainBlendMode::Dodge);
    assert_eq!(burn.grain.as_ref().unwrap().mode, GrainBlendMode::Burn);

    let (_, sketch_pencil) = round_trip(&import_case(8, 100.0, -81.0, 61.0, false, false, false, 100.0, None));
    assert!(painted_with_grain(&sketch_pencil, 1.0, 0.5) > 0.95);

    let (_, height_low) = round_trip(&import_case(9, 8.0, 0.0, 0.0, false, false, false, 50.0, None));
    assert_eq!(height_low.grain.as_ref().unwrap().mode, GrainBlendMode::Subtract);
    assert!((height_low.flow - 0.4).abs() < 1e-5);

    let eff = make_effector(0x10, [25, 0, 0, 0], &[(0.0, 0.0), (1.0, 1.0)]);
    let (_, scaled_eff) = round_trip(&import_case(4, 80.0, 0.0, 0.0, false, false, false, 100.0, Some(eff.clone())));
    assert!((scaled_eff.grain.as_ref().unwrap().depth - 0.2).abs() < 1e-5);
    let scaled_depth = probe_texture_dab(&scaled_eff, 0.0, 0.0).material[0];
    assert!((scaled_depth - 0.05).abs() < 1e-3, "scaled depth under pressure: {scaled_depth}");

    let (_, mode8_eff) = round_trip(&import_case(8, 33.0, -30.0, 4.0, true, false, false, 100.0, Some(eff)));
    assert!((mode8_eff.grain.as_ref().unwrap().depth - 0.25).abs() < 1e-5);
    let mode8_depth = probe_texture_dab(&mode8_eff, 0.0, 0.0).material[0];
    assert!((mode8_depth - 0.0625).abs() < 1e-3, "mode 8 depth under pressure: {mode8_depth}");

    let plain_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Plain".into()), SqlValue::Int(1)]]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", vec![vec![SqlValue::Int(1), SqlValue::Real(40.0)]]),
    ]);
    let plain_read = read_sut(&plain_db, "plain.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let (plain_recipe, plain_snap) = round_trip(&plain_read);
    assert!(plain_recipe.main.texture.is_none() && plain_snap.grain.is_none());
}

fn apply_contact_oracle(tip: f32, adj: f32, load: f32, contrast: f32, softness: f32, rim_relief: f32, rim_fade: f32) -> f32 {
    if tip <= 0.0 { return 0.0; }
    let r = rim_relief * (1.0 - tip);
    let num = 0.5 * load - r + (1.0 + 0.25 * r) * contrast * (adj - 0.5);
    if num <= 0.0 { return 0.0; }
    let u = (num / softness.max(1e-4)).clamp(0.0, 1.0);
    let rim = (tip / rim_fade.max(1e-4)).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u) * rim
}

fn probe_texture_dab(snap: &layer_core::BrushSnapshot, pressure: f32, lean_deg: f32) -> layer_render::Dab {
    stroke_dabs(snap, vec![layer_core::StrokePoint {
        position: layer_core::Point { x: 40.0, y: 40.0 },
        pressure,
        tilt: [lean_deg.to_radians(), 0.0],
        twist: 0.0,
        elapsed_micros: 0,
    }])[0]
}

fn painted_dab_with_grain(snap: &layer_core::BrushSnapshot, dab: &layer_render::Dab, tip: f32, g: f32) -> f32 {
    let textured = match &snap.grain {
        Some(grain) if grain.is_contact() => {
            let adj = adjust_grain_oracle(g, grain.brightness, grain.contrast, grain.invert);
            apply_contact_oracle(tip, adj, dab.material[0], grain.contact_contrast, dab.contact[1], grain.contact_rim_relief, grain.contact_rim_fade)
        }
        Some(grain) => {
            let adj = adjust_grain_oracle(g, grain.brightness, grain.contrast, grain.invert);
            let depth = if grain.placement == GrainPlacement::PerStroke { grain.depth } else { dab.material[0] };
            apply_grain_oracle(tip, adj, depth, grain.mode)
        }
        None => tip,
    };
    (textured * dab.flow).clamp(0.0, 1.0)
}

struct SutTextureCase {
    code: i64,
    density: f64,
    levels: (f64, f64, bool),
    emphasize: bool,
    plot: bool,
    flow: f64,
    mixing: bool,
    deff: Option<Vec<u8>>,
    feff: Option<Vec<u8>>,
}

fn import_sut_texture_case(case: SutTextureCase) -> (layer_core::recipe::Recipe, layer_core::BrushSnapshot) {
    let tex_png = layer_core::tip_masks::encode_tip_png(16, 16, &[128u8; 256]).unwrap();
    let tex_tar = make_tar(&[("thumbnail/thumbnail.png", &tex_png)]);
    let mut tex_blob = vec![0u8; 6];
    tex_blob.extend(utf16le("0:data:tex-contact"));
    tex_blob.extend([0, 0]);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Case".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushFlow REAL, BrushUseWatercolor INTEGER, BrushMixColor REAL, BrushMixAlpha REAL, BrushMixColorExtension REAL, TextureImage BLOB, TextureCompositeMode INTEGER, TextureDensity REAL, TextureBrightness REAL, TextureContrast REAL, TextureReverseDensity INTEGER, TextureStressDensity INTEGER, TextureForPlot INTEGER, TextureDensityEffector BLOB, BrushFlowEffector BLOB)",
            vec![vec![
                SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(case.flow), SqlValue::Int(i64::from(case.mixing)),
                SqlValue::Real(60.0), SqlValue::Real(60.0), SqlValue::Real(50.0),
                SqlValue::Blob(tex_blob), SqlValue::Int(case.code), SqlValue::Real(case.density), SqlValue::Real(case.levels.0), SqlValue::Real(case.levels.1),
                SqlValue::Int(i64::from(case.levels.2)), SqlValue::Int(i64::from(case.emphasize)), SqlValue::Int(i64::from(case.plot)),
                case.deff.map_or(SqlValue::Null, SqlValue::Blob), case.feff.map_or(SqlValue::Null, SqlValue::Blob),
            ]],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:tex-contact".into()), SqlValue::Blob(tex_tar)]]),
    ]);
    let read = read_sut(&db, "contact.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let packed = &read.imported.pack.brushes[0];
    let recipe = packed.recipe.read(&packed.name).unwrap();
    let written = layer_core::recipe::write(&recipe);
    let layer_core::recipe::Reading::Recipe(reopened) = layer_core::recipe::read(written.as_bytes()) else {
        panic!("contact texture recipe did not validate: {written}");
    };
    let compiled = layer_core::recipe::compile(&reopened, &|kind, name| match kind {
        layer_core::recipe::PictureUse::Tip | layer_core::recipe::PictureUse::ColoredTip(_) => Some(layer_core::AssetId::from(format!("tip:{name}").as_str())),
        layer_core::recipe::PictureUse::Texture | layer_core::recipe::PictureUse::ColoredTexture(_) => Some(layer_core::AssetId::from(format!("paper:{name}").as_str())),
        layer_core::recipe::PictureUse::Original | layer_core::recipe::PictureUse::Opaque => None,
    }).unwrap().brush;
    (*reopened, compiled)
}

#[test]
fn clip_studio_pressure_textures_map_through_contact() {
    let linear = [(0.0, 0.0), (1.0, 1.0)];
    let cases = [
        ("J10 Rough Dot", SutTextureCase { code: 9, density: 8.0, levels: (10.0, 2.0, true), emphasize: false, plot: true, flow: 100.0, mixing: false, deff: Some(make_effector(0x10, [25, 0, 0, 0], &linear)), feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.25f32, true),
        ("J14 Painty Pencil", SutTextureCase { code: 2, density: 15.0, levels: (32.0, 0.0, false), emphasize: false, plot: true, flow: 40.0, mixing: true, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.0, false),
        ("J15 Textured Painty", SutTextureCase { code: 2, density: 87.0, levels: (74.0, 70.0, true), emphasize: false, plot: true, flow: 80.0, mixing: true, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.0, false),
        ("J21 Tilty Pencil", SutTextureCase { code: 4, density: 100.0, levels: (4.0, 14.0, false), emphasize: false, plot: true, flow: 40.0, mixing: false, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.0, false),
        ("J13 Pastel", SutTextureCase { code: 8, density: 74.0, levels: (4.0, 26.0, false), emphasize: false, plot: false, flow: 50.0, mixing: true, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.0, false),
        ("Mode 8 on each stamp", SutTextureCase { code: 8, density: 50.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 40.0, mixing: false, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, 0.0, false),
    ];

    for (label, case, p_min, flow_follows_p) in cases {
        let (code, d, (b, c, inv), flow, mixing) = (case.code, case.density, case.levels, case.flow, case.mixing);
        let (recipe, snap) = import_sut_texture_case(case);
        let grain = snap.grain.as_ref().unwrap();
        assert_eq!(grain.mode, GrainBlendMode::Contact, "{label}");
        assert_eq!(grain.contact_rim_relief, 0.0, "{label}");
        assert_eq!(grain.contact_gain, 1.0, "{label}");
        assert_eq!(snap.mixes_stamp_paint(), mixing, "{label}");
        assert!(!snap.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainDepth), "{label}");
        if code != 9 {
            assert!(!recipe.main.rules.iter().any(|r| r.target == "flow" && !matches!(r.effect, layer_core::recipe::Effect::Value(_))), "{label}");
        }
        for p in [0.25f32, 0.4, 0.7, 1.0] {
            let dab = probe_texture_dab(&snap, p, 0.0);
            let mut sum_got = 0.0f32;
            let mut sum_want = 0.0f32;
            for yi in 0..20 {
                let y = (yi as f32 + 0.5) / 20.0;
                for gi in 0..=40 {
                    let g = gi as f32 / 40.0;
                    let (mut rem_got, mut rem_want) = (1.0f32, 1.0f32);
                    for xi in 0..40 {
                        let x = -0.975 + xi as f32 * 0.05;
                        let tip = ((1.0 - x.hypot(y)) / 0.4).clamp(0.0, 1.0);
                        if tip <= 0.0 { continue; }
                        let got = painted_dab_with_grain(&snap, &dab, tip, g);
                        let want = if code == 9 {
                            let dp = (d as f32 / 100.0) * (p_min + (1.0 - p_min) * p);
                            let fp = if flow_follows_p { (flow as f32 / 100.0) * p } else { flow as f32 / 100.0 };
                            fp * csp_texture_law(9, dp, (b as f32, c as f32, inv), false, false, tip, g)
                        } else {
                            let fp = (flow as f32 / 100.0) * p;
                            csp_texture_law(code, d as f32 / 100.0, (b as f32, c as f32, inv), false, false, fp * tip, g)
                        };
                        rem_got *= 1.0 - got;
                        rem_want *= 1.0 - want;
                    }
                    sum_got += 1.0 - rem_got;
                    sum_want += 1.0 - rem_want;
                }
            }
            let mean_got = sum_got / (20.0 * 41.0);
            let mean_want = sum_want / (20.0 * 41.0);
            assert!(mean_got > 0.05, "{label} light stroke empty at p={p}: {mean_got}");
            if p >= 0.4 {
                let ratio = mean_got / mean_want.max(1e-6);
                assert!((0.75..=1.25).contains(&ratio), "{label} p={p}: mean_got={mean_got:.4} mean_want={mean_want:.4} ratio={ratio:.3}");
            }
            for gi in 0..=40 {
                let g = gi as f32 / 40.0;
                let strict_zero = if code == 9 {
                    let dp = (d as f32 / 100.0) * (p_min + (1.0 - p_min) * p);
                    csp_texture_law(9, dp + 1e-4, (b as f32, c as f32, inv), false, false, 1.0, g) == 0.0
                } else {
                    let fp = (flow as f32 / 100.0) * p;
                    csp_texture_law(code, d as f32 / 100.0, (b as f32, c as f32, inv), false, false, fp + 1e-4, g) == 0.0
                };
                if strict_zero {
                    assert_eq!(painted_dab_with_grain(&snap, &dab, 1.0, g), 0.0, "{label} leaked ink at p={p} g={g}");
                }
            }
        }
    }

    let concave = [(0.0, 0.0), (0.6, 0.34), (1.0, 1.0)];
    let (bristle_recipe, bristle) = import_sut_texture_case(SutTextureCase {
        code: 4, density: 100.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 89.0, mixing: true,
        deff: None,
        feff: Some(make_effector(0x90, [0, 0, 0, 7], &concave)),
    });
    assert_eq!(bristle.grain.as_ref().unwrap().mode, GrainBlendMode::Contact);
    assert!(bristle_recipe.main.rules.iter().any(|r| r.id == "contact-pressure" && r.target == "grain_fill_gaps"));
    assert!(bristle.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainFillGaps && m.sensor == layer_core::BrushSensor::Random));
    assert!(!bristle.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainDepth));
    let full_load = probe_texture_dab(&bristle, 1.0, 0.0).material[0];
    let half_load = probe_texture_dab(&bristle, 0.5, 0.0).material[0];
    assert!(half_load < full_load * 0.4, "concave curve lowers midpoint load: half={half_load} full={full_load}");

    let (_, tilted_speed) = import_sut_texture_case(SutTextureCase {
        code: 9, density: 8.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 50.0, mixing: false,
        deff: Some(make_effector_full(44, 0x70, [25, 20, 50, 0], 100, &linear, &linear)), feff: None,
    });
    assert_eq!(tilted_speed.grain.as_ref().unwrap().mode, GrainBlendMode::Contact);
    assert!((probe_texture_dab(&tilted_speed, 1.0, 0.0).flow - 0.5).abs() < 1e-4);
    assert!(tilted_speed.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainFillGaps && m.sensor == layer_core::BrushSensor::TiltMagnitude));
    assert!(tilted_speed.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainFillGaps && m.sensor == layer_core::BrushSensor::Speed));
    let upright_load = probe_texture_dab(&tilted_speed, 1.0, 0.0).material[0];
    assert!(probe_texture_dab(&tilted_speed, 1.0, 90.0).material[0] < upright_load * 0.3);
}

#[test]
fn clip_studio_textures_outside_contact_rule_stay_on_direct_modes() {
    let linear = [(0.0, 0.0), (1.0, 1.0)];
    let cases = [
        ("J07 Dry Brush Inker", SutTextureCase { code: 9, density: 77.0, levels: (73.0, 84.0, false), emphasize: false, plot: true, flow: 64.0, mixing: false, deff: None, feff: None }, GrainBlendMode::Height, 1.0, 0.64),
        ("J08 The Sludger", SutTextureCase { code: 9, density: 43.0, levels: (91.0, 100.0, true), emphasize: false, plot: true, flow: 75.0, mixing: false, deff: None, feff: None }, GrainBlendMode::Height, 0.825, 0.75),
        ("J09 Soft Shader", SutTextureCase { code: 9, density: 75.0, levels: (18.0, -78.0, true), emphasize: false, plot: true, flow: 11.0, mixing: false, deff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)), feff: None }, GrainBlendMode::Height, 1.0, 0.11),
        ("Super Smooth Inker", SutTextureCase { code: 9, density: 50.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 100.0, mixing: false, deff: Some(make_effector(0x10, [71, 0, 0, 0], &linear)), feff: None }, GrainBlendMode::Height, 1.0, 1.0),
        ("Water Dipped", SutTextureCase { code: 2, density: 17.0, levels: (-6.0, -48.0, true), emphasize: false, plot: true, flow: 100.0, mixing: false, deff: Some(make_effector(0x10, [80, 0, 0, 0], &linear)), feff: Some(make_effector(0x90, [34, 0, 0, 15], &linear)) }, GrainBlendMode::Subtract, 0.17, 1.0),
        ("Japanese pencil mode 4", SutTextureCase { code: 4, density: 25.0, levels: (0.0, 0.0, true), emphasize: false, plot: true, flow: 70.0, mixing: false, deff: Some(make_effector(0x10, [30, 0, 0, 0], &linear)), feff: Some(make_effector(0xD0, [0, 0, 90, 79], &linear)) }, GrainBlendMode::Height, 0.0625, 0.70),
        ("Japanese pencil mode 2", SutTextureCase { code: 2, density: 20.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 95.0, mixing: false, deff: Some(make_effector(0x90, [0, 0, 0, 82], &linear)), feff: Some(make_effector(0x90, [36, 0, 53, 9], &linear)) }, GrainBlendMode::Subtract, 0.20, 0.95),
        ("Dry Bristle 3", SutTextureCase { code: 4, density: 100.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 88.0, mixing: true, deff: Some(make_effector(0x90, [0, 0, 0, 87], &linear)), feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, GrainBlendMode::Height, 0.25, 0.88),
        ("Whole stroke code 9", SutTextureCase { code: 9, density: 8.0, levels: (0.0, 0.0, false), emphasize: false, plot: false, flow: 50.0, mixing: false, deff: Some(make_effector(0x10, [25, 0, 0, 0], &linear)), feff: None }, GrainBlendMode::Subtract, 1.0, 0.40),
        ("Emphasize mode 4", SutTextureCase { code: 4, density: 50.0, levels: (0.0, 0.0, false), emphasize: true, plot: true, flow: 40.0, mixing: false, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, GrainBlendMode::Multiply, 1.0, 0.40),
        ("Fixed low flow mode 2", SutTextureCase { code: 2, density: 50.0, levels: (0.0, 0.0, false), emphasize: false, plot: true, flow: 40.0, mixing: false, deff: None, feff: None }, GrainBlendMode::Subtract, 0.50, 0.40),
        ("Whole stroke mode 8", SutTextureCase { code: 8, density: 50.0, levels: (0.0, 0.0, false), emphasize: false, plot: false, flow: 40.0, mixing: false, deff: None, feff: Some(make_effector(0x10, [0, 0, 0, 0], &linear)) }, GrainBlendMode::Height, 0.25, 0.40),
    ];
    for (label, case, mode, depth, want_flow) in cases {
        let (has_deff, has_feff, plot) = (case.deff.is_some(), case.feff.is_some(), case.plot);
        let (_, snap) = import_sut_texture_case(case);
        let grain = snap.grain.as_ref().unwrap();
        assert_eq!(grain.mode, mode, "{label}");
        assert!((grain.depth - depth).abs() < 1e-4, "{label} depth: got={} want={depth}", grain.depth);
        assert!((snap.flow - want_flow).abs() < 1e-4, "{label} flow: got={} want={want_flow}", snap.flow);
        assert_eq!(snap.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainDepth), has_deff && plot, "{label} depth rule");
        assert_eq!(snap.mappings.iter().any(|m| m.target == layer_core::BrushTarget::Flow), has_feff, "{label} flow rule");
        assert!(!snap.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainFillGaps), "{label} fill rule");
    }
}

#[test]
fn big_brush_sets_import_complete_and_in_order_for_all_three_formats() {
    use super::plist::Value as PVal;
    let cancel = AtomicBool::new(false);
    for count in [257usize, 512, 1025] {
        let expected: Vec<String> = (0..count).map(|i| format!("Brush {i:04}")).collect();

        let folders: Vec<PVal> = (0..count).map(|i| PVal::String(format!("f{i}"))).collect();
        let plist = super::plist::writer::write_plist(&PVal::Dict(std::collections::HashMap::from([
            ("name".into(), PVal::String(format!("Set {count}"))),
            ("brushes".into(), PVal::Array(folders)),
        ])));
        let mut entries: Vec<(String, Vec<u8>)> = vec![("brushset.plist".into(), plist)];
        for (i, name) in expected.iter().enumerate() {
            let archive = build_procreate_archive(|b| vec![("name", b.string(name))], 100_000);
            entries.push((format!("f{i}/Brush.archive"), archive));
            if count == 1025 {
                for extra in ["QuickLook/Thumbnail.png", "Reset/Brush.archive", "Extra1", "Extra2"] {
                    entries.push((format!("f{i}/{extra}"), Vec::new()));
                }
            }
        }
        let refs: Vec<(&str, &[u8], u16, u64)> = entries.iter().map(|(n, d)| (n.as_str(), d.as_slice(), 0, d.len() as u64)).collect();
        let pro_zip = build_zip(&refs);
        let pro = read_procreate(&mut Cursor::new(&pro_zip), "big.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        let pro_names: Vec<&str> = pro.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(pro_names, expected);
        assert_eq!(pro.imported.pack.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), expected);

        let nodes: Vec<Vec<SqlValue>> = expected.iter().enumerate().map(|(i, n)| vec![SqlValue::Text(n.clone()), SqlValue::Int((i + 1) as i64)]).collect();
        let vars: Vec<Vec<SqlValue>> = (0..count).map(|i| vec![SqlValue::Int((i + 1) as i64), SqlValue::Real(16.0)]).collect();
        let sut_db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", nodes),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL)", vars),
        ]);
        let sut = read_sut(&sut_db, "big.sutg", Some(300.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
        assert_eq!(sut.manifest.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), expected);
        assert_eq!(sut.imported.pack.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), expected);

        let presets: Vec<Descriptor> = expected.iter().map(|name| {
            Descriptor::new("brushPreset")
                .with("Nm  ", txt(name))
                .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 20.0)).with("Hrdn", unit_f(b"#Prc", 80.0))))
        }).collect();
        let abr_bytes = write_v6_folders(2, &[], &[], &presets, &[], true).unwrap();
        let abr = read_abr(&abr_bytes, "big.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        assert_eq!(abr.manifest.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), expected);
        assert_eq!(abr.imported.pack.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn shared_one_mib_grain_across_512_brushes_fits() {
    let cancel = AtomicBool::new(false);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let noise: Vec<u8> = (0..1024 * 1024).map(|_| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state as u8
    }).collect();
    let grain_png = lossless_png([1024, 1024], SourceChannels::Gray, SampleDepth::U8, &noise).unwrap();
    assert!(grain_png.len() >= (1 << 20), "grain PNG must be at least 1 MiB, got {}", grain_png.len());

    let pattern = PsdPattern {
        mode: 1, width: 1024, height: 1024, name: "Shared".into(), id: "shared-1m".into(),
        palette: None, depth: 8, channels: vec![noise], alpha: None,
    };
    let presets: Vec<Descriptor> = (0..512).map(|i| {
        Descriptor::new("brushPreset")
            .with("Nm  ", txt(&format!("Abr {i}")))
            .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 24.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
            .with("useTexture", Value::Boolean(true))
            .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("shared-1m"))))
    }).collect();
    let abr_bytes = write_v6_folders(2, &[], &[pattern], &presets, &[], true).unwrap();
    let mut abr_budget = BrushJobBudget::for_process().with_max_bytes(64 << 20);
    let abr = read_abr(&abr_bytes, "shared.abr", &mut abr_budget, &cancel).unwrap();
    assert_eq!(abr.manifest.brushes.len(), 512);
    assert_eq!(abr.assets.len(), 1);
    assert!(abr_budget.used_bytes < 16 << 20, "shared grain charged too much: {}", abr_budget.used_bytes);

    let mut tex_blob = vec![0u8; 6];
    tex_blob.extend(utf16le("0:data:shared-1m"));
    tex_blob.extend([0, 0]);
    let nodes: Vec<Vec<SqlValue>> = (1..=512).map(|i| vec![SqlValue::Text(format!("Sut {i}")), SqlValue::Int(i)]).collect();
    let vars: Vec<Vec<SqlValue>> = (1..=512).map(|i| vec![SqlValue::Int(i), SqlValue::Real(24.0), SqlValue::Blob(tex_blob.clone())]).collect();
    let sut_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", nodes),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, TextureImage BLOB)", vars),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:shared-1m".into()), SqlValue::Blob(grain_png.clone())]]),
    ]);
    let mut sut_budget = BrushJobBudget::for_process().with_max_bytes(64 << 20);
    let sut = read_sut(&sut_db, "shared.sutg", Some(300.0), &mut sut_budget, &cancel).unwrap();
    assert_eq!(sut.manifest.brushes.len(), 512);
    assert_eq!(sut.assets.len(), 1);
    assert!(sut_budget.used_bytes < 16 << 20, "shared grain charged too much: {}", sut_budget.used_bytes);

    use super::plist::Value as PVal;
    let folders: Vec<PVal> = (0..512).map(|i| PVal::String(format!("f{i}"))).collect();
    let plist = super::plist::writer::write_plist(&PVal::Dict(std::collections::HashMap::from([
        ("name".into(), PVal::String("Shared Procreate".into())),
        ("brushes".into(), PVal::Array(folders)),
    ])));
    let mut entries: Vec<(String, Vec<u8>)> = vec![("brushset.plist".into(), plist)];
    let arch = build_procreate_archive(|b| vec![("name", b.string("Pro")), ("grainDepth", PVal::Real(1.0))], 100_000);
    for i in 0..512 {
        entries.push((format!("f{i}/Brush.archive"), arch.clone()));
        entries.push((format!("f{i}/Grain.png"), grain_png.clone()));
    }
    let refs: Vec<(&str, &[u8], u16, u64)> = entries.iter().map(|(n, d)| (n.as_str(), d.as_slice(), 0, d.len() as u64)).collect();
    let pro_zip = build_zip(&refs);
    let mut pro_budget = BrushJobBudget::for_process().with_max_bytes((pro_zip.len() as u64).max(64 << 20));
    let pro = read_procreate(&mut Cursor::new(&pro_zip), "shared.brushset", &mut pro_budget, &cancel).unwrap();
    assert_eq!(pro.manifest.brushes.len(), 512);
    assert_eq!(pro.assets.len(), 1);
    assert!(pro_budget.used_bytes < 16 << 20, "shared Procreate grain charged too much: {}", pro_budget.used_bytes);
}

#[test]
fn sut_budget_exhausted_mid_file_keeps_accepted_brushes_with_note() {
    let cancel = AtomicBool::new(false);
    let mk_tip = |seed: u8| {
        let mut s = u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let px: Vec<u8> = (0..128 * 128).map(|_| {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17; s as u8
        }).collect();
        layer_core::tip_masks::encode_tip_png(128, 128, &px).unwrap()
    };
    let key_blob = |k: &str| {
        let mut b = vec![0u8; 6];
        b.extend(utf16le(k));
        b.extend([0, 0]);
        b
    };
    let tips = [mk_tip(11), mk_tip(73), mk_tip(199)];
    let build = |n: usize| {
        let names = ["One", "Two", "Three"];
        let nodes = (0..n).map(|i| vec![SqlValue::Text(names[i].into()), SqlValue::Int((i + 1) as i64)]).collect();
        let vars = (0..n).map(|i| vec![SqlValue::Int((i + 1) as i64), SqlValue::Real(24.0), SqlValue::Int(1), SqlValue::Blob(key_blob(&format!("0:data:t{i}")))]).collect();
        let mats = (0..n).map(|i| vec![SqlValue::Text(format!("0:data:t{i}")), SqlValue::Blob(tips[i].clone())]).collect();
        test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", nodes),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)", vars),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", mats),
        ])
    };
    let full_db = build(3);
    let mut full = BrushJobBudget::for_process();
    let full_read = read_sut(&full_db, "tight.sutg", Some(300.0), &mut full, &cancel).unwrap();
    let working_bytes: u64 = full_read.assets.values().map(|png| png.len() as u64).sum::<u64>() * 2;
    let two_working = full_db.len() as u64 + working_bytes * 2 / 3;
    let three_working = full_db.len() as u64 + working_bytes;
    let mid_cap = two_working + (three_working - two_working) / 2;
    let mut tight = BrushJobBudget::for_process().with_max_bytes(mid_cap);
    let partial = read_sut(&full_db, "tight.sutg", Some(300.0), &mut tight, &cancel).unwrap();
    let names: Vec<&str> = partial.manifest.brushes.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(names, ["One", "Two"]);
    assert!(partial.notes.contains(&BrushImportNote::ProcreateMemoryBudgetPartial { count: 2 }));
    assert_eq!(partial.assets.len(), partial.manifest.required_assets().len());
    assert_eq!(partial.imported.pack.brushes.len(), 2);
}

#[test]
fn sut_headroom_exhausted_stops_set_without_losing_tips_or_textures() {
    let cancel = AtomicBool::new(false);
    let key_blob = |k: &str| {
        let mut b = vec![0u8; 6];
        b.extend(utf16le(k));
        b.extend([0, 0]);
        b
    };

    let preview = layer_core::tip_masks::encode_tip_png(16, 16, &[200u8; 256]).unwrap();
    let mk_noise = |seed: u8, side: usize| {
        let mut s = u64::from(seed).wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(1);
        let px: Vec<u8> = (0..side * side).map(|_| {
            s ^= s << 13; s ^= s >> 7; s ^= s << 17; s as u8
        }).collect();
        layer_core::tip_masks::encode_tip_png(side as u32, side as u32, &px).unwrap()
    };
    let big_layer = clip_material_layer(800, 600, 300, 0);
    let big_tar = make_tar(&[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", &big_layer)]);
    let filler_tip = mk_noise(19, 512);
    let layer_need = 3 * big_layer.len() as u64 + (1 << 20) + 3 * 800 * 600;
    let layer_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![
            vec![SqlValue::Text("Filler".into()), SqlValue::Int(1)],
            vec![SqlValue::Text("Second".into()), SqlValue::Int(2)],
        ]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)", vec![
            vec![SqlValue::Int(1), SqlValue::Real(24.0), SqlValue::Int(1), SqlValue::Blob(key_blob("0:data:filler"))],
            vec![SqlValue::Int(2), SqlValue::Real(24.0), SqlValue::Int(1), SqlValue::Blob(key_blob("0:data:layer-tip"))],
        ]),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![
            vec![SqlValue::Text("0:data:filler".into()), SqlValue::Blob(filler_tip.clone())],
            vec![SqlValue::Text("0:data:layer-tip".into()), SqlValue::Blob(big_tar)],
        ]),
    ]);
    let mut filler_only = BrushJobBudget::for_process();
    let full_layer = read_sut(&layer_db, "headroom-layer.sutg", Some(300.0), &mut filler_only, &cancel).unwrap();
    assert_eq!(full_layer.manifest.brushes.len(), 2);
    let filler_asset_bytes = full_layer.assets.values().map(|p| p.len() as u64).max().unwrap() * 2;
    let layer_cap = layer_db.len() as u64 + layer_need + filler_asset_bytes / 2;
    assert!(layer_db.len() as u64 + layer_need <= layer_cap);
    assert!(layer_db.len() as u64 + filler_asset_bytes + layer_need > layer_cap);
    let mut tight_layer = BrushJobBudget::for_process().with_max_bytes(layer_cap);
    let partial_layer = read_sut(&layer_db, "headroom-layer.sutg", Some(300.0), &mut tight_layer, &cancel).unwrap();
    assert_eq!(partial_layer.manifest.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Filler"]);
    assert!(matches!(partial_layer.manifest.brushes[0].tip, Some(SavedBrushTip::Image { .. })));
    assert!(partial_layer.notes.contains(&BrushImportNote::ProcreateMemoryBudgetPartial { count: 1 }));
    assert!(!partial_layer.notes.contains(&BrushImportNote::SutPreviewTips));
    assert!(!partial_layer.notes.contains(&BrushImportNote::SutMissingMaterials));

    let wide_png = lossless_png([4200, 512], SourceChannels::Gray, SampleDepth::U8, &vec![96u8; 4200 * 512]).unwrap();
    let png_need = 3 * 4200 * 512 + wide_png.len() as u64 + (1 << 20);
    let png_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![
            vec![SqlValue::Text("Filler".into()), SqlValue::Int(1)],
            vec![SqlValue::Text("WideTex".into()), SqlValue::Int(2)],
        ]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, TextureImage BLOB)", vec![
            vec![SqlValue::Int(1), SqlValue::Real(24.0), SqlValue::Int(1), SqlValue::Blob(key_blob("0:data:filler")), SqlValue::Null],
            vec![SqlValue::Int(2), SqlValue::Real(24.0), SqlValue::Int(0), SqlValue::Null, SqlValue::Blob(key_blob("0:data:wide-tex"))],
        ]),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![
            vec![SqlValue::Text("0:data:filler".into()), SqlValue::Blob(filler_tip)],
            vec![SqlValue::Text("0:data:wide-tex".into()), SqlValue::Blob(wide_png)],
        ]),
    ]);
    let filler_used = png_db.len() as u64 + filler_asset_bytes;
    let png_db_cap = png_db.len() as u64 + png_need + filler_asset_bytes / 2;
    assert!(png_db.len() as u64 + png_need <= png_db_cap);
    assert!(filler_used + png_need > png_db_cap);
    let mut tight_png = BrushJobBudget::for_process().with_max_bytes(png_db_cap);
    let partial_png = read_sut(&png_db, "headroom-png.sutg", Some(300.0), &mut tight_png, &cancel).unwrap();
    assert_eq!(partial_png.manifest.brushes.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["Filler"]);
    assert!(matches!(partial_png.manifest.brushes[0].tip, Some(SavedBrushTip::Image { .. })));
    assert!(partial_png.notes.contains(&BrushImportNote::ProcreateMemoryBudgetPartial { count: 1 }));
    assert!(!partial_png.notes.contains(&BrushImportNote::SutMissingMaterials));
}

#[test]
fn procreate_grains_keep_2048_detail_and_canvas_period() {
    use super::plist::Value as PVal;
    let cancel = AtomicBool::new(false);
    let import = |src: [u32; 2], app: f64, scale: f64| {
        let archive = build_procreate_archive(|b| vec![
            ("name", b.string("Grainy")),
            ("grainDepth", PVal::Real(1.0)),
            ("textureApplication", PVal::Real(app)),
            ("textureScale", PVal::Real(scale)),
        ], 100_000);
        let png = lossless_png(src, SourceChannels::Gray, SampleDepth::U8, &vec![140u8; (src[0] * src[1]) as usize]).unwrap();
        let zip = build_zip(&[
            ("Brush.archive", &archive, 0, archive.len() as u64),
            ("Grain.png", &png, 0, png.len() as u64),
        ]);
        let read = read_procreate(&mut Cursor::new(&zip), "grain.brush", &mut BrushJobBudget::for_process(), &cancel).unwrap();
        assert!(!read.notes.contains(&BrushImportNote::ProcreateGrainsCapped));
        let Some(SavedBrushTexture::Image { asset, .. }) = &read.manifest.brushes[0].texture else { panic!() };
        let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
        let extent = stored_paper(id, &read.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent;
        let grain_scale = read.manifest.brushes[0].settings.get("grain_scale").copied().unwrap_or(1.0);
        (extent, grain_scale)
    };
    let per_stroke_k_lod = |extent: [u32; 2], scale: f32| {
        let (_, f) = layer_core::ordered_grain_base(scale);
        let k = (extent[0] as f32 * f * std::f32::consts::FRAC_1_SQRT_2).max(1.0);
        (k, (extent[0] as f32 / k).log2())
    };

    let (ext_ps_2048, sc_ps_2048) = import([2048, 2048], 1.0, 2.0);
    let (ext_ps_1024, sc_ps_1024) = import([1024, 1024], 1.0, 2.0);
    assert_eq!((ext_ps_2048, sc_ps_2048), ([2048, 2048], 1.0));
    assert_eq!((ext_ps_1024, sc_ps_1024), ([1024, 1024], 2.0));
    let (k_2048, lod_2048) = per_stroke_k_lod(ext_ps_2048, sc_ps_2048);
    let (k_1024, lod_1024) = per_stroke_k_lod(ext_ps_1024, sc_ps_1024);
    assert!((k_2048 - k_1024).abs() < 1e-3, "{k_2048} vs {k_1024}");
    assert!((lod_2048 - (lod_1024 + 1.0)).abs() < 1e-3, "{lod_2048} vs {lod_1024}");

    let (ext_mv_2048, sc_mv_2048) = import([2048, 2048], 0.0, 1.25);
    let (ext_mv_1024, sc_mv_1024) = import([1024, 1024], 0.0, 1.25);
    assert_eq!((ext_mv_2048, sc_mv_2048), ([2048, 2048], 1.25));
    assert_eq!((ext_mv_1024, sc_mv_1024), ([1024, 1024], 1.25));
    let (a_2048, _) = layer_core::ordered_grain_base(sc_mv_2048);
    let (a_1024, _) = layer_core::ordered_grain_base(sc_mv_1024);
    assert!((a_2048 - a_1024).abs() < 1e-3);
    let mv_lod_2048 = (ext_mv_2048[0] as f32 / a_2048).log2();
    let mv_lod_1024 = (ext_mv_1024[0] as f32 / a_1024).log2();
    assert!((mv_lod_2048 - (mv_lod_1024 + 1.0)).abs() < 1e-3);

    let (ext_ps_1, sc_ps_1) = import([2048, 2048], 1.0, 1.0);
    assert_eq!((ext_ps_1, sc_ps_1), ([1024, 1024], 1.0));

    let (ext_rect_mv, sc_rect_mv) = import([2048, 1024], 0.0, 1.0);
    assert_eq!((ext_rect_mv, sc_rect_mv), ([2048, 2048], 1.0));
    let (ext_rect_ps, sc_rect_ps) = import([2048, 1024], 1.0, 2.0);
    assert_eq!((ext_rect_ps, sc_rect_ps), ([2048, 2048], 1.0));
    let (k_rect, _) = per_stroke_k_lod(ext_rect_ps, sc_rect_ps);
    assert!((k_rect - k_1024).abs() < 1e-3);
}

#[test]
fn procreate_64_mib_grain_threshold_caps_at_1024_with_notice() {
    use super::plist::Value as PVal;
    let cancel = AtomicBool::new(false);
    let base_png = lossless_png([2048, 2048], SourceChannels::Gray, SampleDepth::U8, &vec![128u8; 2048 * 2048]).unwrap();
    let padded_png = |seed: u8, target_len: usize| {
        let iend = base_png.len() - 12;
        let pad_data_len = target_len - base_png.len() - 12;
        let mut body = Vec::with_capacity(4 + pad_data_len);
        body.extend_from_slice(b"pADd");
        body.push(seed);
        body.resize(4 + pad_data_len, 0);
        let mut out = Vec::with_capacity(target_len);
        out.extend_from_slice(&base_png[..iend]);
        out.extend_from_slice(&(pad_data_len as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(&layer_core::package::archive::crc32(&body).to_be_bytes());
        out.extend_from_slice(&base_png[iend..]);
        assert_eq!(out.len(), target_len);
        out
    };
    let each = 13_421_772usize;
    let g0 = padded_png(1, each);
    let g1 = padded_png(2, each);
    let g2 = padded_png(3, each);
    let g3 = padded_png(4, each);
    let exact_last = (64 * 1024 * 1024) - 4 * each;
    let g4_under = padded_png(5, exact_last);
    let g4_over = padded_png(6, exact_last + 1);
    let arch = build_procreate_archive(|b| vec![("name", b.string("B")), ("grainDepth", PVal::Real(1.0))], 100_000);
    let plist = b"<plist><dict><key>name</key><string>Threshold</string><key>brushes</key><array>\
        <string>f0</string><string>f1</string><string>f2</string><string>f3</string><string>f4</string><string>dup</string>\
        </array></dict></plist>";
    let build_set = |g4: &[u8]| build_zip(&[
        ("brushset.plist", plist, 0, plist.len() as u64),
        ("f0/Brush.archive", &arch, 0, arch.len() as u64), ("f0/Grain.png", &g0, 0, g0.len() as u64),
        ("f1/Brush.archive", &arch, 0, arch.len() as u64), ("f1/Grain.png", &g1, 0, g1.len() as u64),
        ("f2/Brush.archive", &arch, 0, arch.len() as u64), ("f2/Grain.png", &g2, 0, g2.len() as u64),
        ("f3/Brush.archive", &arch, 0, arch.len() as u64), ("f3/Grain.png", &g3, 0, g3.len() as u64),
        ("f4/Brush.archive", &arch, 0, arch.len() as u64), ("f4/Grain.png", g4, 0, g4.len() as u64),
        ("dup/Brush.archive", &arch, 0, arch.len() as u64), ("dup/Grain.png", &g0, 0, g0.len() as u64),
    ]);

    let under_zip = build_set(&g4_under);
    let under = read_procreate(&mut Cursor::new(&under_zip), "under.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert!(!under.notes.contains(&BrushImportNote::ProcreateGrainsCapped));
    let Some(SavedBrushTexture::Image { asset, .. }) = &under.manifest.brushes[0].texture else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &under.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [2048, 2048]);

    let over_zip = build_set(&g4_over);
    let over = read_procreate(&mut Cursor::new(&over_zip), "over.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert!(over.notes.contains(&BrushImportNote::ProcreateGrainsCapped));
    let Some(SavedBrushTexture::Image { asset, .. }) = &over.manifest.brushes[0].texture else { panic!() };
    let id = layer_core::paper::paper_id_from_asset(asset).unwrap();
    assert_eq!(stored_paper(id, &over.assets[&(BrushAssetKind::Texture, id.into())]).unwrap().extent, [1024, 1024]);
}

fn c2f_typed_layer(width: u32, height: u32, packing: layer_psd::clip::tiles::Packing, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    use layer_psd::clip::tiles::Packing;
    let (grid_w, grid_h) = (width.div_ceil(256), height.div_ceil(256));
    let (first, second, bit_packed) = match packing {
        Packing::Ink => (1, 0, false),
        Packing::Gray => (1, 1, false),
        Packing::Color => (1, 4, false),
        Packing::Monochrome => (1, 1, true),
        _ => panic!("unsupported test packing"),
    };
    let mut tiles = Vec::with_capacity((grid_w * grid_h) as usize);
    for ty in 0..grid_h {
        for tx in 0..grid_w {
            let mut buf = match packing {
                Packing::Ink => vec![0u8; 256 * 256],
                Packing::Gray => vec![0u8; 2 * 256 * 256],
                Packing::Color => vec![0u8; 5 * 256 * 256],
                Packing::Monochrome => vec![0u8; 2 * 256 * 32],
                _ => unreachable!(),
            };
            let rows = (height - ty * 256).min(256);
            let cols = (width - tx * 256).min(256);
            for y in 0..rows {
                for x in 0..cols {
                    let [r, g, b, a] = pixel(tx * 256 + x, ty * 256 + y);
                    let at = (y * 256 + x) as usize;
                    match packing {
                        Packing::Ink => buf[at] = a,
                        Packing::Gray => {
                            buf[at] = a;
                            buf[256 * 256 + at] = r;
                        }
                        Packing::Color => {
                            buf[at] = a;
                            let base = 256 * 256 + at * 4;
                            buf[base..base + 4].copy_from_slice(&[b, g, r, 0]);
                        }
                        Packing::Monochrome => {
                            let byte = (y * 32 + x / 8) as usize;
                            let bit = 0x80 >> (x % 8);
                            if a >= 128 { buf[byte] |= bit; }
                            if r >= 128 { buf[256 * 32 + byte] |= bit; }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            tiles.push(Some(psd_format::compression::zip_compress(&buf)));
        }
    }
    let attr = layer_psd::clip::test_support::make_offscreen_attr(width, height, grid_w, grid_h, false, first, second, bit_packed);
    c2f_offscreen_layer(0, attr, &tiles)
}

type OffscreenEntry = (Vec<u8>, Vec<Option<Vec<u8>>>);

fn c2f_multi_offscreen(entries: &[OffscreenEntry]) -> Vec<u8> {
    let rows: Vec<_> = entries.iter().enumerate().map(|(idx, (attr, tiles))| {
        vec![
            SqlValue::Int(idx as i64 + 1),
            SqlValue::Blob(attr.clone()),
            SqlValue::Blob(layer_psd::clip::test_support::make_block_stream(tiles, true)),
        ]
    }).collect();
    let mut database = test_database(&[(
        "Offscreen",
        "CREATE TABLE Offscreen(_PW_ID INTEGER PRIMARY KEY, Attribute BLOB, BlockData BLOB)",
        rows,
    )]);
    database[..5120].fill(0xA5);
    let chunk = |kind: &[u8; 4], data: &[u8]| {
        let body = [&kind[..], data].concat();
        [&(data.len() as u32).to_le_bytes()[..], &body, &layer_core::package::archive::crc32(&body).to_le_bytes()].concat()
    };
    [
        &b"\x89C2F\r\n\x1a\n"[..],
        &chunk(b"HEAD", &[]),
        &chunk(b"dATA", &[&[1, 0][..], &[7; 8], &database[..5120]].concat()),
        &chunk(b"dATA", &[&[0, 0][..], &database[5120..]].concat()),
        &chunk(b"TAIL", &[]),
    ].concat()
}

fn sut_pattern_blob(keys: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for key in keys {
        out.extend([0u8; 6]);
        out.extend(utf16le(key));
        out.extend([0u8; 2]);
    }
    out
}

#[test]
fn clip_studio_colored_tips_follow_packing_and_mixing_across_variants_and_empty_surfaces() {
    use layer_core::PictureColor;
    use layer_core::tip_masks::{PictureKind, decode_tip_picture_png};
    use layer_psd::clip::tiles::Packing;

    let ink_layer = c2f_typed_layer(16, 16, Packing::Ink, |_, _| [0, 0, 0, 210]);
    let gray_11_layer = c2f_typed_layer(16, 16, Packing::Gray, |x, _| {
        if x < 8 { [11, 11, 11, 191] } else { [255, 255, 255, 255] }
    });
    let gray_zero_layer = c2f_typed_layer(16, 16, Packing::Gray, |_, _| [0, 0, 0, 240]);
    let black_rgb_layer = c2f_typed_layer(16, 16, Packing::Color, |_, _| [0, 0, 0, 255]);
    let color_layer = c2f_typed_layer(600, 200, Packing::Color, |x, _| {
        if x < 300 { [220, 40, 20, 255] } else { [0, 0, 0, 0] }
    });
    let empty_rgb_plus_ink = {
        let empty_attr = layer_psd::clip::test_support::make_offscreen_attr(64, 64, 1, 1, false, 1, 4, false);
        let ink_attr = layer_psd::clip::test_support::make_offscreen_attr(16, 16, 1, 1, false, 1, 0, false);
        let mut ink_tile = vec![0u8; 256 * 256];
        for y in 0..16 { ink_tile[y * 256..y * 256 + 16].fill(180); }
        c2f_multi_offscreen(&[
            (empty_attr, vec![None]),
            (ink_attr, vec![Some(psd_format::compression::zip_compress(&ink_tile))]),
        ])
    };
    let preview = layer_core::tip_masks::encode_tip_png(8, 8, &[200; 64]).unwrap();
    let mat = |key: &str, layer: &[u8]| {
        vec![SqlValue::Text(key.into()), SqlValue::Blob(make_tar(&[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", layer)]))]
    };
    let rand_eff = make_effector(0x80, [0, 0, 0, -100i32 as u32], &[]);
    let variant_row = |id: i64, keys: &[&str], mix: i64, spray: i64, jitter: i64, tex: Option<&str>| {
        vec![
            SqlValue::Int(id),
            SqlValue::Real(40.0),
            SqlValue::Int(1),
            SqlValue::Blob(sut_pattern_blob(keys)),
            SqlValue::Int(mix),
            SqlValue::Int(spray),
            SqlValue::Real(30.0),
            SqlValue::Int(jitter),
            SqlValue::Real(if jitter != 0 { 40.0 } else { 0.0 }),
            SqlValue::Blob(rand_eff.clone()),
            SqlValue::Real(0.0),
            SqlValue::Real(0.0),
            tex.map_or(SqlValue::Null, |k| SqlValue::Blob(sut_pattern_blob(&[k]))),
            SqlValue::Real(100.0),
        ]
    };
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", [
            ("Ink", 1),
            ("Gray11Dry", 2),
            ("Gray11Mix", 3),
            ("GrayZeroDry", 4),
            ("BlackRgbDry", 5),
            ("BlackRgbMix", 6),
            ("ColorSprayJitterTexDry", 7),
            ("ColorSprayJitterTexMix", 8),
            ("EmptyRgbWithInk", 9),
        ].into_iter().map(|(n, id)| vec![SqlValue::Text(n.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushUseWatercolor INTEGER, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushChangePatternColor INTEGER, BrushHueChange REAL, BrushHueChangeEffector BLOB, BrushSubColor REAL, BrushStrokeSubColor REAL, TextureImage BLOB, TextureDensity REAL)",
            vec![
                variant_row(1, &["0:data:ink"], 0, 0, 0, None),
                variant_row(2, &["0:data:gray11"], 0, 0, 0, None),
                variant_row(3, &["0:data:gray11"], 1, 0, 0, None),
                variant_row(4, &["0:data:gray0"], 0, 0, 0, None),
                variant_row(5, &["0:data:blackrgb"], 0, 0, 0, None),
                variant_row(6, &["0:data:blackrgb"], 1, 0, 0, None),
                variant_row(7, &["0:data:color"], 0, 1, 1, Some("0:data:gray11")),
                variant_row(8, &["0:data:color"], 1, 1, 1, Some("0:data:gray11")),
                variant_row(9, &["0:data:emptyrgb"], 0, 0, 0, None),
            ],
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            vec![
                mat("0:data:ink", &ink_layer),
                mat("0:data:gray11", &gray_11_layer),
                mat("0:data:gray0", &gray_zero_layer),
                mat("0:data:blackrgb", &black_rgb_layer),
                mat("0:data:color", &color_layer),
                mat("0:data:emptyrgb", &empty_rgb_plus_ink),
            ],
        ),
    ]);

    let read = read_sut(&db, "typed.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(read.notes.contains(&BrushImportNote::TipsScaledDown));
    let by_name: HashMap<&str, (&PackBrush, layer_core::recipe::Recipe, u64)> = read.manifest.brushes.iter()
        .zip(read.imported.pack.brushes.iter())
        .map(|(mb, pb)| {
            let ver = serde_json::from_str::<serde_json::Value>(pb.recipe.text()).unwrap()["version"].as_u64().unwrap();
            (mb.name.as_str(), (mb, pb.recipe.read("").unwrap(), ver))
        })
        .collect();

    let tip_of = |name: &str| {
        let (mb, recipe, ver) = &by_name[name];
        let Some(SavedBrushTip::Image { asset, color, .. }) = &mb.tip else { panic!("{name}: {:?}", mb.tip) };
        let id = tip_id_from_asset(asset).unwrap();
        let pic = decode_tip_picture_png(&read.assets[&(BrushAssetKind::Tip, id.into())]).unwrap();
        (asset.clone(), *color, pic, recipe.clone(), *ver)
    };

    let (_, ink_c, ink_p, _, ink_v) = tip_of("Ink");
    assert_eq!((ink_c, ink_p.kind, ink_v), (None, PictureKind::Gray, 1));
    assert_eq!(ink_p.pixels[0], 210);

    let (g11_dry_a, g11_dry_c, g11_dry_p, g11_dry_r, g11_dry_v) = tip_of("Gray11Dry");
    let (g11_mix_a, g11_mix_c, _, g11_mix_r, g11_mix_v) = tip_of("Gray11Mix");
    assert_eq!(g11_dry_a, g11_mix_a, "dry and mixing variants reuse one cached asset");
    assert_eq!((g11_dry_c, g11_mix_c), (Some(PictureColor::SecondColor), Some(PictureColor::Main)));
    assert_eq!((g11_dry_p.kind, g11_dry_p.width, g11_dry_p.height), (PictureKind::GrayAlpha, 16, 16));
    assert_eq!(&g11_dry_p.pixels[0..2], &[11, 191]);
    assert_eq!(&g11_dry_p.pixels[8 * 2..8 * 2 + 2], &[255, 255]);
    assert_eq!(g11_dry_r.main.tip.images[0].color, Some(PictureColor::SecondColor));
    assert_eq!(g11_mix_r.main.tip.images[0].color, Some(PictureColor::Main));
    assert_eq!((g11_dry_v, g11_mix_v), (2, 2));

    let (_, g0_c, g0_p, g0_r, _) = tip_of("GrayZeroDry");
    assert_eq!((g0_c, g0_p.kind, g0_r.main.tip.images[0].color), (Some(PictureColor::SecondColor), PictureKind::GrayAlpha, Some(PictureColor::SecondColor)));
    assert_eq!(&g0_p.pixels[0..2], &[0, 240]);

    let (blk_dry_a, blk_dry_c, blk_dry_p, blk_dry_r, _) = tip_of("BlackRgbDry");
    let (blk_mix_a, blk_mix_c, _, blk_mix_r, _) = tip_of("BlackRgbMix");
    assert_eq!(blk_dry_a, blk_mix_a);
    assert_eq!((blk_dry_c, blk_mix_c, blk_dry_p.kind), (Some(PictureColor::Picture), Some(PictureColor::Main), PictureKind::Rgba));
    assert_eq!(&blk_dry_p.pixels[0..4], &[0, 0, 0, 255]);
    assert_eq!(blk_dry_r.main.tip.images[0].color, Some(PictureColor::Picture));
    assert_eq!(blk_mix_r.main.tip.images[0].color, Some(PictureColor::Main));

    let (col_dry_a, col_dry_c, col_dry_p, col_dry_r, _) = tip_of("ColorSprayJitterTexDry");
    let (col_mix_a, col_mix_c, _, col_mix_r, _) = tip_of("ColorSprayJitterTexMix");
    assert_eq!(col_dry_a, col_mix_a);
    assert_eq!((col_dry_c, col_mix_c), (Some(PictureColor::Picture), Some(PictureColor::Main)));
    assert_eq!((col_dry_p.kind, col_dry_p.width, col_dry_p.height), (PictureKind::Rgba, 512, 512));
    assert_eq!(col_dry_r.main.tip.images[0].color, Some(PictureColor::Picture));
    assert_eq!(col_mix_r.main.tip.images[0].color, Some(PictureColor::Main));
    let mid_px = &col_dry_p.pixels[(256 * 512 + 100) * 4..(256 * 512 + 100) * 4 + 4];
    assert_eq!(mid_px, &[220, 40, 20, 255], "scaled 600x200 RGB tip is centered in 512x512 without dark fringes");
    let top_px = &col_dry_p.pixels[100 * 4..100 * 4 + 4];
    assert_eq!(top_px, &[0, 0, 0, 0]);
    let Some(SavedBrushTexture::Image { asset: tex_asset, color: tex_color }) = &by_name["ColorSprayJitterTexDry"].0.texture else { panic!() };
    assert_eq!(*tex_color, None, "ordinary TextureImage stays one-ink even when sharing a Gray material");
    let tex_id = layer_core::paper::paper_id_from_asset(tex_asset).unwrap();
    assert!(stored_paper(tex_id, &read.assets[&(BrushAssetKind::Texture, tex_id.into())]).is_ok());

    let (_, emp_c, emp_p, _, emp_v) = tip_of("EmptyRgbWithInk");
    assert_eq!((emp_c, emp_p.kind, emp_v), (None, PictureKind::Gray, 1));
    assert_eq!(emp_p.pixels[0], 180);
}

#[test]
fn clip_studio_colored_ribbons_handle_rotation_mixed_kinds_bounds_and_budget() {
    use layer_core::PictureColor;
    use layer_core::tip_masks::{PictureKind, decode_strip_picture_png};
    use layer_psd::clip::tiles::Packing;

    let red_a = c2f_typed_layer(16, 16, Packing::Color, |_, _| [240, 20, 10, 255]);
    let green_1px_b = c2f_typed_layer(16, 1, Packing::Color, |_, _| [20, 230, 30, 255]);
    let blue_c = c2f_typed_layer(16, 8, Packing::Color, |_, _| [10, 40, 240, 255]);
    let gray_piece = c2f_typed_layer(16, 16, Packing::Gray, |_, _| [200, 200, 200, 255]);
    let ink_piece = c2f_typed_layer(16, 16, Packing::Ink, |_, _| [0, 0, 0, 220]);
    let huge_piece = c2f_typed_layer(2048, 2048, Packing::Color, |_, _| [180, 90, 40, 255]);
    let narrow_tall_piece = c2f_typed_layer(16384, 1, Packing::Color, |_, _| [180, 90, 40, 255]);

    let preview = layer_core::tip_masks::encode_tip_png(8, 8, &[200; 64]).unwrap();
    let mat = |key: &str, layer: &[u8]| {
        vec![SqlValue::Text(key.into()), SqlValue::Blob(make_tar(&[("thumbnail/thumbnail.png", &preview), ("data/material_0.layer", layer)]))]
    };
    let ribbon_row = |id: i64, keys: &[&str], order: i64, rot: f64, mix: i64| {
        vec![
            SqlValue::Int(id),
            SqlValue::Real(40.0),
            SqlValue::Int(1),
            SqlValue::Blob(sut_pattern_blob(keys)),
            SqlValue::Int(1),
            SqlValue::Int(order),
            SqlValue::Real(rot),
            SqlValue::Int(mix),
        ]
    };
    let make_db = |nodes: Vec<(&str, i64)>, variants: Vec<Vec<SqlValue>>, mats: Vec<Vec<SqlValue>>| {
        test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", nodes.into_iter().map(|(n, id)| vec![SqlValue::Text(n.into()), SqlValue::Int(id)]).collect()),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushRibbon INTEGER, BrushPatternOrderType INTEGER, BrushRotation REAL, BrushUseWatercolor INTEGER)", variants),
            ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", mats),
        ])
    };

    let db_abcb = make_db(
        vec![("AbcbDry", 1), ("AbcbMix", 2), ("GrayPlusInk", 3)],
        vec![
            ribbon_row(1, &["0:data:a", "0:data:b", "0:data:c"], 1, 0.0, 0),
            ribbon_row(2, &["0:data:a", "0:data:b", "0:data:c"], 1, 0.0, 1),
            ribbon_row(3, &["0:data:g", "0:data:i"], 0, 0.0, 0),
        ],
        vec![
            mat("0:data:a", &red_a),
            mat("0:data:b", &green_1px_b),
            mat("0:data:c", &blue_c),
            mat("0:data:g", &gray_piece),
            mat("0:data:i", &ink_piece),
        ],
    );
    let read = read_sut(&db_abcb, "ribbons.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(!read.notes.contains(&BrushImportNote::SutRibbonColorLeftOff));
    let dry = &read.manifest.brushes[0];
    let mix = &read.manifest.brushes[1];
    let gi = &read.manifest.brushes[2];
    assert_eq!(dry.settings["spacing"], 0.02);
    assert_eq!(dry.settings["overlap"], layer_core::BrushAccumulation::Max as u8 as f32);
    assert_eq!(dry.settings["grain_placement"], layer_core::GrainPlacement::FollowsStroke as u8 as f32);
    assert_eq!(dry.settings["grain_start_at_stroke_start"], 1.0);
    let Some(SavedBrushTexture::Image { asset: dry_tex, color: dry_c }) = &dry.texture else { panic!() };
    let Some(SavedBrushTexture::Image { color: mix_c, .. }) = &mix.texture else { panic!() };
    assert_eq!((*dry_c, *mix_c), (Some(PictureColor::Picture), Some(PictureColor::Main)));
    let dry_id = layer_core::paper::paper_id_from_asset(dry_tex).unwrap();
    let strip = decode_strip_picture_png(&read.assets[&(BrushAssetKind::Texture, dry_id.into())]).unwrap();
    assert_eq!((strip.kind, strip.width, strip.height), (PictureKind::Rgba, 26, 16));
    let px = |x: usize| &strip.pixels[(8 * strip.width as usize + x) * 4..(8 * strip.width as usize + x) * 4 + 4];
    assert_eq!(px(0), &[240, 20, 10, 255], "A");
    assert_eq!(px(16), &[20, 230, 30, 255], "B (1 px)");
    assert_eq!(px(17), &[10, 40, 240, 255], "C");
    assert_eq!(px(25), &[20, 230, 30, 255], "B repeated in A-B-C-B");

    let Some(SavedBrushTexture::Image { asset: gi_tex, color: gi_c }) = &gi.texture else { panic!() };
    assert_eq!(*gi_c, Some(PictureColor::SecondColor));
    let gi_id = layer_core::paper::paper_id_from_asset(gi_tex).unwrap();
    let gi_strip = decode_strip_picture_png(&read.assets[&(BrushAssetKind::Texture, gi_id.into())]).unwrap();
    assert_eq!((gi_strip.kind, gi_strip.width, gi_strip.height), (PictureKind::GrayAlpha, 32, 16));
    assert_eq!(&gi_strip.pixels[(8 * 32) * 2..(8 * 32) * 2 + 2], &[200, 255]);
    assert_eq!(&gi_strip.pixels[(8 * 32 + 16) * 2..(8 * 32 + 16) * 2 + 2], &[0, 220], "Ink piece widens with weight 0");

    let db_mixed = make_db(
        vec![("Mixed", 1)],
        vec![ribbon_row(1, &["0:data:a", "0:data:g"], 0, 0.0, 0)],
        vec![mat("0:data:a", &red_a), mat("0:data:g", &gray_piece)],
    );
    let mixed = read_sut(&db_mixed, "mixed.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(mixed.notes.contains(&BrushImportNote::SutRibbonColorLeftOff));
    let Some(SavedBrushTexture::Image { asset: mix_tex, color: None }) = &mixed.manifest.brushes[0].texture else {
        panic!("{:?}", mixed.manifest.brushes[0].texture);
    };
    let mix_id = layer_core::paper::paper_id_from_asset(mix_tex).unwrap();
    assert!(stored_paper(mix_id, &mixed.assets[&(BrushAssetKind::Texture, mix_id.into())]).is_ok());

    let db_scaled = make_db(
        vec![("Scaled", 1)],
        vec![ribbon_row(1, &["0:data:h1", "0:data:h2"], 0, 0.0, 0)],
        vec![mat("0:data:h1", &huge_piece), mat("0:data:h2", &huge_piece)],
    );
    let scaled = read_sut(&db_scaled, "scaled.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(scaled.notes.contains(&BrushImportNote::TipsScaledDown));
    assert!(!scaled.notes.contains(&BrushImportNote::SutRibbonColorLeftOff));
    let Some(SavedBrushTexture::Image { asset: sc_tex, color: Some(PictureColor::Picture) }) = &scaled.manifest.brushes[0].texture else {
        panic!("{:?}", scaled.manifest.brushes[0].texture);
    };
    let sc_id = layer_core::paper::paper_id_from_asset(sc_tex).unwrap();
    let sc_strip = decode_strip_picture_png(&scaled.assets[&(BrushAssetKind::Texture, sc_id.into())]).unwrap();
    assert_eq!(sc_strip.kind, PictureKind::Rgba);
    assert!(sc_strip.width <= 4096 && sc_strip.height <= 4096);
    assert!(u64::from(sc_strip.width) * u64::from(sc_strip.height) <= layer_core::tip_masks::MAX_COLOR_STRIP_TEXELS);

    let db_over = make_db(
        vec![("TooManyRepeats", 1)],
        vec![ribbon_row(1, &["0:data:tall"], 0, 0.0, 0)],
        vec![mat("0:data:tall", &narrow_tall_piece)],
    );
    let over = read_sut(&db_over, "over.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!(over.notes.contains(&BrushImportNote::SutRibbonColorLeftOff));
    let Some(SavedBrushTexture::Image { asset: ov_tex, color: None }) = &over.manifest.brushes[0].texture else {
        panic!("{:?}", over.manifest.brushes[0].texture);
    };
    let ov_id = layer_core::paper::paper_id_from_asset(ov_tex).unwrap();
    assert!(stored_paper(ov_id, &over.assets[&(BrushAssetKind::Texture, ov_id.into())]).is_ok());

    let rotated_pair = make_db(
        vec![("RotBudget", 1)],
        vec![ribbon_row(1, &["0:data:h1", "0:data:h2"], 0, 0.0, 0)],
        vec![mat("0:data:h1", &huge_piece), mat("0:data:h2", &huge_piece)],
    );
    let tight = rotated_pair.len() as u64 + 28 * 1024 * 1024;
    let err = read_sut(&rotated_pair, "budget.sut", None, &mut BrushJobBudget::for_process().with_max_bytes(tight), &AtomicBool::new(false));
    assert_eq!(err.err(), Some(BrushImportRefusal::MemoryBudget));
}

#[test]
fn clip_studio_normal_blend_maps_to_mix_as_one_and_exclusions_keep_legacy() {
    let slot = |key: &str| {
        let path = utf16le(key);
        [&((8 + path.len()) as i32).to_be_bytes()[..], &(path.len() as i32).to_be_bytes(), &path].concat()
    };
    let tex_ref = [&8i32.to_be_bytes()[..], &1i32.to_be_bytes(), &slot("0:data:paper")].concat();
    let paper_png = layer_core::tip_masks::encode_tip_png(8, 8, &[180u8; 64]).unwrap();
    let paper_mat = make_tar(&[("thumbnail/thumbnail.png", &paper_png)]);
    let eff = |drivers: u32| -> Vec<u8> {
        [40u32, 0, drivers, 25, 100, 100, 100, 0, 0, 0].iter().flat_map(|w| w.to_be_bytes()).collect()
    };

    let import_case = |extra_cols: &str, extra_vals: Vec<SqlValue>, with_mat: bool| -> (layer_core::recipe::Recipe, layer_core::BrushSnapshot) {
        let schema = format!(
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushUseWaterColor INTEGER, BrushWaterColor INTEGER, BrushMixColor REAL, BrushMixAlpha REAL, BrushMixColorExtension REAL{extra_cols})"
        );
        let mut row = vec![
            SqlValue::Int(1), SqlValue::Real(50.0), SqlValue::Real(0.6), SqlValue::Int(0),
            SqlValue::Int(1), SqlValue::Int(0), SqlValue::Real(50.0), SqlValue::Real(33.0), SqlValue::Real(25.0),
        ];
        row.extend(extra_vals);
        let mut tables = vec![
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)".to_string(), vec![vec![SqlValue::Text("Case".into()), SqlValue::Int(1)]]),
            ("Variant", schema, vec![row]),
        ];
        if with_mat {
            tables.push(("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)".to_string(), vec![vec![SqlValue::Text("0:data:paper".into()), SqlValue::Blob(paper_mat.clone())]]));
        }
        let borrowed: Vec<(&str, &str, Vec<Vec<SqlValue>>)> = tables.iter().map(|(n, s, r)| (*n, s.as_str(), r.clone())).collect();
        let db = test_database(&borrowed);
        let read = read_sut(&db, "case.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        let rec = pairs::recipes(&read).remove(0);
        let snap = read.imported.pack.brushes[0].painted().unwrap();
        (rec, snap)
    };

    let (eligible_rec, eligible) = import_case("", vec![], false);
    assert!(eligible.wet_mix.mix_as_one);
    assert!((eligible.wet_mix.charge - 0.25).abs() < 1e-6);
    assert!((eligible.wet_mix.dilution - 0.67).abs() < 1e-6);
    assert!((eligible.wet_mix.pull - 5.0 / 6.0).abs() < 1e-6);
    assert_eq!((eligible.wet_mix.attack, eligible.wet_mix.mix_space, eligible.rendering.accumulation), (1.0, layer_core::ColorMixSpace::Classic, layer_core::BrushAccumulation::Flow));
    assert!((eligible.spacing - 0.006).abs() < 1e-6);
    assert_eq!((eligible.wet_mix.over_paint, eligible.wet_mix.blur, eligible.wet_mix.average), (0.0, 0.0, 0.0));
    assert_eq!(eligible_rec.main.settings.get("mix_as_one"), Some(&layer_core::recipe::table::Value::Switch(true)));

    let (dropped_tex_rec, dropped_tex) = import_case(
        ", TextureImage BLOB, TextureCompositeMode INTEGER, TextureDensity REAL, TextureForPlot INTEGER",
        vec![SqlValue::Blob(tex_ref.clone()), SqlValue::Int(4), SqlValue::Real(20.0), SqlValue::Int(0)],
        true,
    );
    assert!(dropped_tex.wet_mix.mix_as_one && dropped_tex.grain.is_none());
    for recipe in [&eligible_rec, &dropped_tex_rec] {
        for key in ["over_paint", "blur", "average_pickup", "wet_transparency"] { assert!(!recipe.main.settings.contains_key(key), "{key}"); }
    }

    let zero_amount_db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("ZeroAmount".into()), SqlValue::Int(1)]]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseWaterColor INTEGER, BrushWaterColor INTEGER, BrushMixColor REAL, BrushMixAlpha REAL, BrushMixColorExtension REAL)", vec![
            vec![SqlValue::Int(1), SqlValue::Real(50.0), SqlValue::Int(1), SqlValue::Int(0), SqlValue::Real(0.0), SqlValue::Real(40.0), SqlValue::Real(50.0)],
        ]),
    ]);
    let zero_amount_read = read_sut(&zero_amount_db, "zero.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let zero_amount_snap = zero_amount_read.imported.pack.brushes[0].painted().unwrap();
    assert!(zero_amount_snap.wet_mix.mix_as_one);
    assert!((zero_amount_snap.wet_mix.charge - 0.0).abs() < 1e-6 && (zero_amount_snap.wet_mix.dilution - 0.6).abs() < 1e-6);

    let texture = ", TextureImage BLOB, TextureCompositeMode INTEGER, TextureDensity REAL, TextureForPlot INTEGER";
    let textured = |plot| vec![SqlValue::Blob(tex_ref.clone()), SqlValue::Int(3), SqlValue::Real(40.0), SqlValue::Int(plot)];
    let (_, whole) = import_case(texture, textured(0), true);
    assert_eq!((whole.wet_mix.mix_as_one, whole.grain.as_ref().map(|grain| grain.placement)), (true, Some(layer_core::GrainPlacement::PerStroke)));

    let spray = ", BrushUseSpray INTEGER, BrushRibbon INTEGER, BrushSprayDensity INTEGER, BrushSpraySize REAL, BrushSpraySizeSyncBrushSize INTEGER, BrushSizeUnit INTEGER, BrushSpraySizeUnit INTEGER, BrushSprayUseFixedPoint INTEGER, BrushAdjustFlowByInterval INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER";
    let sprayed = |count| [1, 0, count, 40, 0, 0, 0, 0, 0, 0, 0].map(SqlValue::Int).to_vec();
    let (_, single) = import_case(spray, sprayed(1), false);
    assert!(single.wet_mix.mix_as_one && single.shape.count == 1 && single.diameter == 40.0 && single.path.scatter_radial);

    let pressed = |amount: u32, density: u32| {
        let columns = ", BrushMixColorEffector BLOB, BrushMixAlphaEffector BLOB";
        let (recipe, snap) = import_case(columns, [amount, density].map(|drivers| SqlValue::Blob(eff(drivers))).to_vec(), false);
        assert!(snap.wet_mix.mix_as_one);
        assert_eq!(layer_core::recipe::compile(&recipe, &|_, _| None).unwrap().brush.mappings, snap.mappings);
        [0.0, 0.5, 1.0].map(|pressure| {
            let at = |target, base: f32| snap.mappings.iter().filter(|rule| rule.target == target && rule.sensor == layer_core::BrushSensor::Pressure)
                .fold(base, |value, rule| value * (rule.curve.sample(pressure) * rule.output_scale + rule.output_bias));
            [at(layer_core::BrushTarget::Deposit, snap.wet_mix.charge), at(layer_core::BrushTarget::Dilution, snap.wet_mix.dilution)]
        })
    };
    let expect = |found: [[f32; 2]; 3], shares: [[f32; 2]; 3]| for (found, [amount, density]) in found.into_iter().zip(shares) {
        assert!((found[0] - (0.5 * amount).powi(2)).abs() < 2e-3 && (found[1] - (1.0 - 0.33 * density)).abs() < 2e-3, "{found:?} for {amount} {density}");
    };
    expect(pressed(0x10, 0x10), [[0.25, 0.25], [0.625, 0.625], [1.0, 1.0]]);
    expect(pressed(0x10, 0), [[0.25, 1.0], [0.625, 1.0], [1.0, 1.0]]);
    expect(pressed(0, 0x10), [[1.0, 0.25], [1.0, 0.625], [1.0, 1.0]]);

    let exclusions: &[(&str, &str, Vec<SqlValue>, bool)] = &[
        ("texture on every stamp", texture, textured(1), true),
        ("dual tips", ", UseDualBrush INTEGER", vec![SqlValue::Int(1)], false),
        ("behind blend", ", CompositeMode INTEGER", vec![SqlValue::Int(31)], false),
        ("multiply blend", ", CompositeMode INTEGER", vec![SqlValue::Int(2)], false),
        ("pigment mode", ", BrushColorMixingMode INTEGER", vec![SqlValue::Int(1)], false),
        ("pigment lms", ", BrushLmsLinearity REAL", vec![SqlValue::Real(0.5)], false),
        ("four particles at once", spray, sprayed(4), false),
        ("amount by pressure and at random", ", BrushMixColorEffector BLOB", vec![SqlValue::Blob(eff(0x90))], false),
        ("density by tilt", ", BrushMixAlphaEffector BLOB", vec![SqlValue::Blob(eff(0x20))], false),
        ("stretch dynamics", ", BrushMixColorExtensionEffector BLOB", vec![SqlValue::Blob(eff(0x10))], false),
    ];
    for (label, cols, vals, with_mat) in exclusions {
        let (_, snap) = import_case(cols, vals.clone(), *with_mat);
        assert!(!snap.wet_mix.mix_as_one, "{label} must keep legacy mapping");
    }

    for (label, wc, alpha) in [("running", 1, 50.0), ("smear", 2, 50.0), ("zero density", 0, 0.0)] {
        let db = test_database(&[
            ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text(label.into()), SqlValue::Int(1)]]),
            ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseWaterColor INTEGER, BrushWaterColor INTEGER, BrushMixColor REAL, BrushMixAlpha REAL, BrushMixColorExtension REAL)", vec![
                vec![SqlValue::Int(1), SqlValue::Real(50.0), SqlValue::Int(1), SqlValue::Int(wc), SqlValue::Real(50.0), SqlValue::Real(alpha), SqlValue::Real(25.0)],
            ]),
        ]);
        let read = read_sut(&db, "excl.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        assert!(!read.imported.pack.brushes[0].painted().unwrap().wet_mix.mix_as_one, "{label} must keep legacy mapping");
    }
}
