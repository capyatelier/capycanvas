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
    let res = read_brush_file(&mut Cursor::new(&legacy), "legacy.abr", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(res.manifest.brushes.len(), 2);
    let comp = &res.manifest.brushes[0];
    assert_eq!(comp.settings.get("size"), Some(&48.0));
    assert_eq!(comp.settings.get("spacing"), Some(&0.35));
    assert!((comp.settings["angle"] - (-30.0f32.to_radians())).abs() < 1e-5);
    let samp = &res.manifest.brushes[1];
    assert_eq!(samp.name, "Ink Tip");
    assert_eq!(samp.settings.get("anti_aliasing"), Some(&0.0));
    let SavedBrushTip::Image { asset } = samp.tip.as_ref().unwrap() else { panic!("expected sampled tip") };
    let tip_id = tip_id_from_asset(asset).unwrap();
    let (tw, th, tpx) = decode_tip_png(&res.assets[&(BrushAssetKind::Tip, tip_id.into())]).unwrap();
    assert_eq!((tw, th), (4, 4));
    assert_eq!(tpx[4 + 1], 255);
    assert_eq!(tpx[0], 0);

    let big_w = 600u32;
    let big_h = 300u32;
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
    assert!((b0.settings["flow@pressure"] - 0.8).abs() < 1e-5);
    assert_eq!(b0.settings.get("blend_mode"), Some(&(BrushBlendMode::ColorBurn as u8 as f32)));
    assert_eq!(b0.settings.get("grain_mode"), Some(&(GrainBlendMode::Height as u8 as f32)));
    assert_eq!(b0.settings.get("grain_placement"), Some(&(GrainPlacement::CanvasFixed as u8 as f32)));
    let SavedBrushTip::Image { asset: big_tip_asset } = b0.tip.as_ref().unwrap() else { panic!() };
    let (dw, dh, _) = decode_tip_png(&parsed.assets[&(BrushAssetKind::Tip, tip_id_from_asset(big_tip_asset).unwrap().into())]).unwrap();
    assert_eq!((dw, dh), (512, 512));
    let SavedBrushTexture::Image { asset: tex_asset } = b0.texture.as_ref().unwrap() else { panic!() };
    let tex_img = stored_paper(layer_core::paper::paper_id_from_asset(tex_asset).unwrap(), &parsed.assets[&(BrushAssetKind::Texture, layer_core::paper::paper_id_from_asset(tex_asset).unwrap().into())]).unwrap();
    assert_eq!(tex_img.extent, [16, 8]);
    assert!(parsed.notes.contains(&BrushImportNote::TipsScaledDown));
    assert!(parsed.notes.contains(&BrushImportNote::AbrDualBrushFirstTipOnly));
    assert!(parsed.notes.contains(&BrushImportNote::AbrMissingTips { count: 1 }));
    assert!(parsed.notes.contains(&BrushImportNote::AbrMissingTextures { count: 1 }));
    assert!(parsed.notes.contains(&BrushImportNote::AbrUnsupportedDynamics), "a scatter driven by an unsupported control must say so");
    assert_eq!(parsed.manifest.brushes[1].settings.get("scatter_across"), Some(&1.0));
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
    s1.insert("spacing".into(), 0.22);
    s1.insert("angle".into(), -0.5);
    s1.insert("opacity".into(), 0.8);
    s1.insert("flow".into(), 0.65);
    s1.insert("size@pressure".into(), 0.7);
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name: "Graphite Stamp".into(), set: Some(PortableSetRef::Own(set_uid)), settings: s1,
        colors: BTreeMap::new(), curves: layer_ui::CurveOverrides::from([(PenInput::Pressure.into(), layer_ui::CurveChoice::Points(vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]]))]),
        tip: Some(SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_id) }),
        second_tip: None,
        texture: None, brush_type: None, meta: None,
    });
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Pencil),
        name: "Dry Pencil".into(), set: Some(PortableSetRef::Own(set_uid)), settings: BTreeMap::new(),
        colors: BTreeMap::new(), curves: BTreeMap::new(), tip: None, second_tip: None, texture: None, brush_type: None, meta: None,
    });

    let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let loss = abr_export_loss_notes(&manifest, &loc);
    assert!(loss.iter().any(|n| n.contains("pen curves")));
    assert!(loss.iter().any(|n| n.contains("Dry media")));

    let abr_bytes = export_abr(&manifest, |kind, id| match (kind, id) {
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
            colors: BTreeMap::new(), curves: BTreeMap::new(), tip: None, second_tip: None, texture: None, brush_type: None, meta: None,
        });
    }
    let abr_bytes = export_abr(&manifest, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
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
    assert_eq!(gpen.settings.get("grain_mode"), Some(&(GrainBlendMode::Outline as u8 as f32)));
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
    assert_eq!(big.manifest.brushes.len(), 256);
    assert!(big.notes.contains(&BrushImportNote::SutBrushLimit { limit: 256 }));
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
    let Some(SavedBrushTip::Image { asset }) = &read.manifest.brushes[0].tip else { panic!("{:?}", read.manifest.brushes[0].tip) };
    let (side, _, mask) = decode_tip_png(&read.assets[&(BrushAssetKind::Tip, tip_id_from_asset(asset).unwrap().into())]).unwrap();
    (side, mask, read.notes.contains(&BrushImportNote::SutPreviewTips))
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
    let Some(SavedBrushTexture::Image { asset }) = &read.manifest.brushes[0].texture else { panic!() };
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
    assert!(mask[255 * 512 + 10] > 0 && mask[255 * 512 + 500] > 0, "the thin line spans the reduced tip");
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
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, FlickerReduction INTEGER, FlickerReductionBySpeed INTEGER, BrushUseRevision INTEGER, BrushRevisionBySpeed INTEGER, BrushSharpenCorner INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL, BrushSizeEffector BLOB)",
            vec![
                vec![SqlValue::Int(1), SqlValue::Real(40.0), off(), off(), off(), on(), off(), off(), off(), SqlValue::Real(30.0), rising()],
                vec![SqlValue::Int(2), SqlValue::Real(40.0), off(), missing(), off(), off(), off(), off(), missing(), SqlValue::Real(30.0), rising()],
                vec![SqlValue::Int(3), SqlValue::Real(40.0), off(), off(), on(), off(), off(), on(), off(), SqlValue::Real(30.0), rising()],
            ],
        ),
    ]);
    let read = read_sut(&db, "switches.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let snapshot = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        layer_ui::ToolMemory::configured_for_export(brush.base_preset().unwrap() as u32, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap()
    };
    let (off, unsaid, starts) = (snapshot("Off"), snapshot("Unsaid"), snapshot("Starts"));
    assert_eq!((off.stabilization.strength, off.taper.for_input(false).lengths()), (0.0, None));
    assert!(unsaid.stabilization.strength > 0.0);
    assert_eq!(unsaid.taper.for_input(false).lengths(), Some([BrushTaper::AUTO_WIDTHS; 2]));
    assert_eq!(starts.stabilization.strength, unsaid.stabilization.strength);
    assert_eq!((starts.taper.mode, starts.taper.fixed_widths[0]), (TaperMode::Fixed, 0.75));
}

#[test]
fn clip_studio_fixed_stabilization_imports_its_strength() {
    let rows = [
        ("Inker", Some(50), Some(0), Some(0), Some(0), Some(0.5)),
        ("Chain", Some(50), Some(0), Some(1), Some(0), Some(0.5)),
        ("Light", Some(6), Some(0), Some(0), Some(0), Some(0.06)),
        ("Full", Some(100), Some(0), Some(1), Some(0), Some(1.0)),
        ("Off", Some(0), Some(0), Some(0), Some(0), Some(0.0)),
        ("Over", Some(101), Some(0), Some(0), Some(0), None),
        ("Fire", Some(0), Some(0), Some(1), Some(0), None),
        ("Speed", Some(50), Some(1), Some(0), Some(0), None),
        ("Corner", Some(50), Some(0), Some(0), Some(1), None),
        ("Unsaid", Some(50), Some(0), None, Some(0), None),
    ];
    let int = |v: Option<i64>| v.map_or(SqlValue::Null, SqlValue::Int);
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, FlickerReduction INTEGER, FlickerReductionBySpeed INTEGER, BrushUseRevision INTEGER, BrushSharpenCorner INTEGER)",
            rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Int(id), SqlValue::Real(40.0), int(row.1), int(row.2), int(row.3), int(row.4)]).collect(),
        ),
    ]);
    let read = read_sut(&db, "steady.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    for row in rows {
        let brush = read.manifest.brushes.iter().find(|b| b.name == row.0).unwrap();
        assert_eq!(brush.settings.get("smoothing_strength").map(|v| (v * 1000.0).round() / 1000.0), row.5, "{}", row.0);
    }
    let inker = read.manifest.brushes.iter().find(|b| b.name == "Inker").unwrap();
    let snapshot = layer_ui::ToolMemory::configured_for_export(inker.base_preset().unwrap() as u32, &inker.settings, &inker.colors, &inker.curves, inker.images(), inker.brush_type).unwrap();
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
        read_sut(&db, "thickness.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap().manifest
    };
    let random_factors = |brush: &PackBrush, target: layer_core::BrushTarget| {
        let snap = layer_ui::ToolMemory::configured_for_export(brush.base_preset().unwrap() as u32, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let random = snap.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Random).unwrap();
        let scale = if target == layer_core::BrushTarget::Aspect { snap.aspect } else { 1.0 };
        [0.0, 0.5, 1.0].map(|u| scale * (random.output_bias + random.output_scale * random.curve.sample(u)))
    };
    let manifest = read(&rows);
    let saved = layer_ui::brush_pack::parse_manifest_strict(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert_eq!(saved.version, layer_ui::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
    for half in [&manifest.brushes[0], &saved.brushes[0]] {
        let heights = random_factors(half, layer_core::BrushTarget::Aspect).map(|aspect| 100.0 / aspect);
        for (height, expected) in heights.into_iter().zip([100.0, 74.96, 50.0]) {
            assert!((height - expected).abs() < 0.1, "{height} {expected}");
        }
        for (size, expected) in random_factors(half, layer_core::BrushTarget::Diameter).into_iter().zip([0.78, 0.89, 1.0]) {
            assert!((size - expected).abs() < 1e-3, "{size} {expected}");
        }
        assert_eq!(curve_keys(half), ["roundness@random"]);
        assert!(!half.settings.contains_key("size_jitter"));
    }
    for brush in &manifest.brushes[1..] {
        assert_eq!(brush.settings.get("roundness"), Some(&1.0), "{}", brush.name);
        assert!(curve_keys(brush).is_empty(), "{}", brush.name);
    }
    assert_eq!(read(&rows[1..2]).version, 1);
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
    let Some(SavedBrushTexture::Image { asset }) = &parsed.manifest.brushes[1].texture else { panic!() };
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
    let read = read_brush_file(&mut Cursor::new(&zip), "wide.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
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
    let read = read_brush_file(&mut Cursor::new(&zip), "tall.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert!((read.manifest.brushes[0].settings["grain_scale"] - 1.0).abs() < 1e-6);
}

#[test]
fn photoshop_texture_depth_varies_only_with_texture_each_tip() {
    let pattern = PsdPattern {
        mode: 1, width: 16, height: 16, name: "Grain".into(), id: "grain".into(), palette: None, depth: 8,
        channels: vec![vec![128; 256]], alpha: None,
    };
    let preset = |name: &str, each_tip: bool| Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("grain"))))
        .with("TxtC", Value::Boolean(each_tip))
        .with("minimumDepth", unit_f(b"#Prc", 25.0))
        .with("textureDepthDynamics", brvr(2, 40.0, 0.0));
    let abr = write_v6_folders(2, &[], &[pattern], &[preset("Off", false), preset("On", true)], &[], true).unwrap();
    let parsed = read_abr(&abr, "depth.abr", &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let depth = |k: usize| ["grain_depth@pressure", "grain_depth@random"].map(|key| parsed.manifest.brushes[k].settings.get(key).copied());
    assert_eq!(depth(0), [None, None]);
    assert_eq!(depth(1), [Some(0.75), Some(0.4)]);
}

#[test]
fn brush_sizes_given_in_pixels_import_past_the_slider_limit() {
    let configured = |brush: &PackBrush| {
        let base = brush.base_preset().unwrap() as u32;
        layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap().diameter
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

#[test]
fn clip_studio_three_point_pressure_graphs_bend_towards_their_middle_point() {
    let graphs = [
        ("Cel", &[(0.0, 0.0), (0.493421, 0.0), (1.0, 1.0)][..], 0.2544),
        ("Pencil", &[(0.0, 0.0), (0.993421, 0.0), (1.0, 1.0)], 0.0877),
        ("Chalk", &[(0.0, 0.0), (0.684211, 0.0), (1.0, 1.0)], 0.1700),
        ("Pastel", &[(0.0, 0.0), (0.881579, 0.122699), (1.0, 1.0)], 0.1648),
        ("Four", &[(0.0, 0.0), (0.25, 0.6), (0.75, 0.4), (1.0, 1.0)], 0.5),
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
    assert_eq!((auto.settings["spacing"], auto.settings.get("spacing@pressure")), (0.10, None));
}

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
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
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
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Int(1), SqlValue::Blob(slots)]],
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
    let Some(SavedBrushTip::Images { assets, order: BrushTipOrder::Repeat }) = &read.manifest.brushes[0].tip else { panic!("{:?}", read.manifest.brushes[0].tip) };
    assert_eq!(assets.len(), 3);
    assert!(assets[0] == assets[1] && assets[1] != assets[2]);
    assert_eq!(read.assets.keys().filter(|(kind, _)| *kind == BrushAssetKind::Tip).count(), 2);

    let mut written = Vec::new();
    write_capybrushes(&mut written, &read.manifest, |kind, id| read.assets.get(&(kind, id.into())).cloned().ok_or(BrushImportRefusal::MissingAsset)).unwrap();
    let again = read_capybrushes(&mut Cursor::new(written), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(again.manifest.brushes[0].tip, read.manifest.brushes[0].tip);
}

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
    let read = read_brush_file(&mut Cursor::new(&zip), "one.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    read.manifest.brushes.into_iter().next().unwrap()
}

#[test]
fn procreate_moving_grain_turns_with_the_stroke_and_texturized_grain_stays_put() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let grain_of = |application: f64, rotation: f64, orientation: f64| {
        let brush = procreate_brush_with(vec![
            ("textureApplication", application), ("textureZoom", 1.0), ("textureOffsetJitter", 1.0), ("textureRotation", rotation), ("grainOrientation", orientation),
        ], &[("Grain.png", &grain)]);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let grain = snap.grain.unwrap();
        (grain.scale_with_size, grain.offset_jitter, grain.rotate_with_stroke, brush.settings.get("grain_rotation").map(|r| (r * 1000.0).round() / 1000.0))
    };
    assert_eq!(grain_of(1.0, 1.0, 1.0), (0.0, false, 0.0, Some(1.0)));
    assert_eq!(grain_of(0.0, 1.0, 1.0), (0.0, true, 1.0, None));
    assert_eq!(grain_of(0.0, -1.0, 3.0), (0.0, true, -1.0, Some(-1.571)));
}

#[test]
fn procreate_moving_grain_zoom_runs_from_following_size_to_cropped() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let grows = |mut fields: Vec<(&'static str, f64)>| {
        fields.push(("textureApplication", 0.0));
        let brush = procreate_brush_with(fields, &[("Grain.png", &grain)]);
        let base = brush.base_preset().unwrap() as u32;
        layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap().grain.unwrap().scale_with_size
    };
    assert_eq!([1.0, 0.0, 0.25].map(|zoom| grows(vec![("textureZoom", zoom)])), [0.0, 1.0, 0.75]);
    assert_eq!(grows(vec![("textureZoom", 0.25), ("grainDepth", 0.0)]), 0.25);
    let graph = procreate_brush_with_curves(vec![("textureApplication", 0.0), ("textureZoom", 0.25)], &[("dynamicsPressureGrainZoomCurve", &[(0.0, 0.0), (1.0, 1.0)])], &[("Grain.png", &grain)]);
    assert_eq!(graph.settings.get("grain_grows"), Some(&0.25));
}

#[test]
fn procreate_grain_depth_jitter_varies_depth_at_random() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let random_depth = |minimum: f64| {
        let brush = procreate_brush_with(vec![("textureApplication", 0.0), ("grainDepth", 1.0), ("grainDepthMinimum", minimum), ("textureDepthTilt", 0.0), ("grainDepthJitter", 0.25)], &[("Grain.png", &grain)]);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        snap.mappings.iter().find(|m| m.target == layer_core::BrushTarget::GrainDepth && m.sensor == layer_core::BrushSensor::Random).map(|m| (m.curve.sample(0.0) * m.output_scale + m.output_bias, m.curve.sample(1.0) * m.output_scale + m.output_bias))
    };
    let (low, high) = random_depth(0.0).unwrap();
    assert!((low - 0.75).abs() < 1e-4 && (high - 1.0).abs() < 1e-4, "{low} {high}");
    assert_eq!(random_depth(0.2), None);
}

#[test]
fn procreate_randomized_shapes_start_each_stroke_at_a_random_turn() {
    let turn = |randomised: f64| {
        let brush = procreate_brush(vec![("shapeRandomise", randomised), ("shapeRotation", 1.0), ("shapeScatter", 0.2)]);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let turns: Vec<_> = snap.mappings.iter().filter(|m| m.sensor == layer_core::BrushSensor::StrokeRandom && m.target == layer_core::BrushTarget::Rotation)
            .map(|m| (m.combine, m.curve.sample(0.0) * m.output_scale + m.output_bias, m.curve.sample(1.0) * m.output_scale + m.output_bias)).collect();
        (turns, brush.settings.get("angle_follow").copied(), brush.settings.contains_key("initial_direction"), brush.settings.get("rotation_jitter").copied())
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
            ("dynamicsJitterLightness", 0.25), ("dynamicsJitterDarkness", darker), ("dynamicsJitterStrokeLightness", 0.1), ("dynamicsJitterStrokeDarkness", darker), ("dynamicsPressureBrightness", 0.5),
        ]);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let range = |sensor: BrushSensor| snap.mappings.iter().find(|m| m.target == BrushTarget::Lightness && m.sensor == sensor)
            .map(|m| (m.combine, ((m.curve.sample(0.0) * m.output_scale + m.output_bias) * 100.0).round() / 100.0, ((m.curve.sample(1.0) * m.output_scale + m.output_bias) * 100.0).round() / 100.0));
        (range(BrushSensor::Random), range(BrushSensor::StrokeRandom), range(BrushSensor::Pressure).is_some(), snap.color_dynamics.stamp_lightness_jitter, snap.color_dynamics.stroke_lightness_jitter)
    };
    let add = layer_core::BrushCombine::Add;
    assert_eq!(lightness(0.0), (Some((add, 0.0, 0.25)), Some((add, 0.0, 0.1)), true, 0.0, 0.0));
    assert_eq!(lightness(0.05), (None, None, true, 0.25, 0.1));
}

#[test]
fn procreate_faint_wet_and_burnt_edges_are_reported() {
    let edge_notes = |fields: Vec<(&'static str, f64)>| {
        let archive = build_procreate_archive(|b| [vec![("name", b.string("Brush"))], fields.iter().map(|&(key, v)| (key, super::plist::Value::Real(v))).collect()].concat(), 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_brush_file(&mut Cursor::new(&zip), "edges.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.notes.iter().filter(|n| **n == BrushImportNote::ProcreateEdgesLeftOut).count()
    };
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.005)]), 1);
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.005), ("burntEdgesAmount", 0.005)]), 1);
    assert_eq!(edge_notes(vec![("wetEdgesAmount", 0.0), ("burntEdgesAmount", 0.0)]), 0);
}

#[test]
fn procreate_fast_strokes_get_thinner_and_fainter() {
    let factors = |fields: Vec<(&'static str, f64)>, target: layer_core::BrushTarget, sensor: layer_core::BrushSensor, at: [f32; 3]| {
        let brush = procreate_brush(fields);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        snap.mappings.iter().find(|m| m.target == target && m.sensor == sensor)
            .map(|m| at.map(|t| ((m.output_bias + m.output_scale * m.curve.sample(t)) * 1000.0).round() / 1000.0))
    };
    let (speed, fade, pressure) = (layer_core::BrushSensor::Speed, layer_core::BrushSensor::FadeSteps, layer_core::BrushSensor::Pressure);
    let (diameter, opacity) = (layer_core::BrushTarget::Diameter, layer_core::BrushTarget::Opacity);
    let both = || vec![("dynamicsSpeedSize", 0.6), ("dynamicsSpeedOpacity", 0.3), ("dynamicsFalloff", 0.5), ("dynamicsPressureSize", 1.0)];
    assert_eq!(factors(both(), diameter, speed, [0.0, 0.5, 1.0]), Some([1.0, 1.0, 0.827]));
    assert_eq!(factors(both(), opacity, speed, [0.0, 0.5, 1.0]), Some([1.0, 1.0, 0.797]));
    assert_eq!(factors(both(), opacity, fade, [0.0, 0.5, 1.0]), Some([1.0, 0.207, 0.0]));
    assert_eq!(factors(both(), diameter, pressure, [0.0, 0.5, 1.0]), Some([0.0, 0.5, 1.0]));
    assert_eq!(factors(vec![("dynamicsSpeedSize", 0.6)], diameter, speed, [0.0, 0.5, 1.0]), Some([1.0, 1.0, 0.827]));
    assert_eq!(factors(vec![("dynamicsSpeedSize", 0.6)], opacity, speed, [0.0, 0.5, 1.0]), None);
    assert_eq!(factors(vec![("dynamicsSpeedOpacity", 0.3)], opacity, speed, [0.0, 0.5, 1.0]), Some([1.0, 1.0, 0.797]));
    assert!(curve_keys(&procreate_brush(vec![("dynamicsSpeedSize", -0.5)])).is_empty());
}

#[test]
fn procreate_grain_height_modes_import_from_both_numberings() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let mode = |fields: Vec<(&'static str, f64)>| procreate_brush_with(fields, &[("Grain.png", &grain)]).settings.get("grain_mode").copied();
    let as_value = |mode: GrainBlendMode| Some(mode as u8 as f32);
    assert_eq!(mode(vec![("grainBlendMode", 27.0)]), as_value(GrainBlendMode::Height));
    assert_eq!(mode(vec![("grainBlendModeExtended", 28.0), ("grainBlendMode", 27.0)]), as_value(GrainBlendMode::LinearHeight));
    assert_eq!(mode(vec![("grainBlendModeExtended", 30.0)]), as_value(GrainBlendMode::Height));
    assert_eq!(mode(vec![("grainBlendModeExtended", 31.0)]), as_value(GrainBlendMode::LinearHeight));
    assert_eq!(mode(vec![("grainBlendModeExtended", 29.0)]), as_value(GrainBlendMode::Multiply));
}

#[test]
fn procreate_stock_tips_and_grains_pick_capy_stand_ins_by_whole_words() {
    use layer_core::paper::paper_asset_id;
    use layer_core::{ROUGH_BLOB_TIP_ASSET, SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET, WATERCOLOR_TIP_TEXTURE_ASSET};
    let stock = |key: &'static str, path: &str| {
        let archive = build_procreate_archive(|b| vec![("name", b.string("Stock")), (key, b.string(path))], 100_000);
        let zip = build_zip(&[("Brush.archive", &archive, 0, archive.len() as u64)]);
        let read = read_brush_file(&mut Cursor::new(&zip), "stock.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.manifest.brushes.into_iter().next().unwrap()
    };
    let round = |path: &str| {
        let brush = stock("bundledShapePath", path);
        assert_eq!(brush.tip, Some(SavedBrushTip::Round), "{path}");
        brush.settings["hardness"]
    };
    assert_eq!(
        ["Hard", "Medium-Hard", "Medium", "Soft", "Shade", "Blank"].map(|name| round(&format!("Brush-Preset-{name}.png"))),
        [0.95, 0.75, 0.5, 0.15, 0.15, 1.0],
    );
    let image = |path: &str| stock("bundledShapePath", path).tip;
    let builtin = |asset: &str| Some(SavedBrushTip::Image { asset: asset.into() });
    assert_eq!(image("Brush-Artery-Burst.jpg"), builtin(SPLATTER_TIP_ASSET));
    assert_eq!(image("Brush-Preset-Halftone.png"), builtin(SCATTERED_DOTS_TIP_ASSET));
    assert_eq!(image("Brush-Artery-Water-Bleed.jpg"), builtin(WATERCOLOR_TIP_TEXTURE_ASSET));
    assert_eq!(image("Procreate_Library/Shearwater_Shape.png"), builtin(ROUGH_BLOB_TIP_ASSET));

    let paper = |path: &str| stock("bundledGrainPath", path).texture;
    let builtin_paper = |id: &str| Some(SavedBrushTexture::Image { asset: paper_asset_id(id) });
    assert_eq!(paper("Pastel-Board-Coarse.jpg"), builtin_paper("coarse_sanded"));
    assert_eq!(paper("Pastel-Board-Wash.jpg"), builtin_paper("cold_press"));
    assert_eq!(paper("Brush-Artery-Charcoal-Rough.jpg"), builtin_paper("sanded_pastel"));
    assert_eq!(paper("Brush-Preset-Square-Dots.jpg"), builtin_paper("pastel_paper"));
    assert_eq!(paper("Brush-Artery-Worn-Dots.jpg"), builtin_paper("sand"));
    assert_eq!(paper("Procreate_Library/Sandpiper_Grain.png"), builtin_paper(layer_core::paper::DEFAULT_PAPER));
    assert_eq!(paper("Brush-Preset-Blank.png"), None);
}

#[test]
fn procreate_orientations_turn_shapes_and_grains_by_quarter_turns() {
    let grain = layer_core::tip_masks::encode_tip_png(16, 16, &[128; 256]).unwrap();
    let turned = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush_with(fields, &[("Grain.png", &grain)]);
        let quarter_turns = |key: &str| (brush.settings.get(key).copied().unwrap_or(0.0) / std::f32::consts::FRAC_PI_2).round();
        (quarter_turns("angle"), quarter_turns("grain_rotation"), brush.settings.contains_key("grain_invert"))
    };
    let shape = |orientation: f64| turned(vec![("shapeOrientation", orientation)]).0;
    assert_eq!([1.0, 2.0, 3.0, 4.0, 5.0].map(shape), [0.0, -2.0, 1.0, -1.0, 0.0]);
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
    use layer_core::BrushAccumulation::{Flow, Gradual, Max};
    let render = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush([vec![("dynamicsMix", 0.5)], fields].concat());
        (brush.settings["overlap"], brush.settings.contains_key("dilution"))
    };
    let (flow, max, gradual) = (Flow as u8 as f32, Max as u8 as f32, Gradual as u8 as f32);
    assert_eq!([0.0, 1.0, 2.0, 3.0].map(|kind| render(vec![("dynamicsRenderType", kind)])), [(flow, false), (flow, false), (max, false), (flow, true)]);
    assert_eq!(render(vec![("dynamicsGlazeType", 2.0), ("renderingRecursiveMixing", 1.0)]), (max, false));
    assert_eq!(render(vec![("dynamicsGlaze", 1.0)]), (flow, false));
    assert_eq!(render(vec![("dynamicsGlaze", 0.0), ("renderingMaxTransfer", 1.0)]), (flow, true));
    assert_eq!(render(vec![("renderingMaxTransfer", 1.0)]), (max, true));
    assert_eq!(render(vec![("renderingRecursiveMixing", 1.0), ("renderingMaxTransfer", 1.0)]), (flow, true));
    assert_eq!(render(vec![("renderingRecursiveMixing", 1.0), ("renderingModulatedTransfer", 1.0)]), (gradual, true));
    assert_eq!(render(vec![("dynamicsRenderType", 7.0), ("dynamicsGlaze", 1.0), ("renderingRecursiveMixing", 1.0), ("renderingModulatedTransfer", 1.0)]), (gradual, true));
}

#[test]
fn procreate_spacing_jitter_and_speed_only_widen_the_gap() {
    let spacing = |extra: Vec<(&'static str, f64)>| {
        let brush = procreate_brush([vec![("plotSpacingVersion", 1.0), ("plotSpacing", 0.1)], extra].concat());
        ["spacing", "spacing_jitter", "spacing@speed"].map(|key| brush.settings.get(key).map(|v| (v * 1000.0).round() / 1000.0))
    };
    assert_eq!(spacing(vec![("plotSpacingJitter", 2.0), ("plotSpacingSpeed", 0.0)]), [Some(0.2), Some(0.5), None]);
    assert_eq!(spacing(vec![("plotSpacingJitter", 0.0), ("plotSpacingSpeed", 0.5)]), [Some(0.15), None, Some(0.333)]);
    assert_eq!(spacing(vec![("plotSpacingJitter", 2.0), ("plotSpacingSpeed", 0.5)]), [Some(0.1), Some(0.2), None]);
    assert_eq!(spacing(vec![("plotSpacingJitter", 2.0)]), [Some(0.1), Some(0.2), None]);
    let graph = procreate_brush_with_curves(
        vec![("plotSpacingVersion", 1.0), ("plotSpacing", 0.1), ("plotSpacingJitter", 2.0), ("plotSpacingSpeed", 0.0)],
        &[("dynamicsPressurePlotSpacingJitter", &[(0.0, 0.0), (1.0, 1.0)])],
        &[],
    );
    assert_eq!(graph.settings.get("spacing"), Some(&0.1));

    let factors = |fields: Vec<(&'static str, f64)>, target: layer_core::BrushTarget| {
        let brush = procreate_brush([vec![("plotSpacingVersion", 1.0), ("plotSpacing", 0.1), ("plotSpacingJitter", 0.0), ("plotSpacingSpeed", 0.5)], fields].concat());
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        snap.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::Speed)
            .map(|m| [0.0, 0.7, 1.0].map(|t| ((m.output_bias + m.output_scale * m.curve.sample(t)) * 1000.0).round() / 1000.0))
    };
    assert_eq!(factors(vec![("dynamicsSpeedSize", 0.6)], layer_core::BrushTarget::Spacing), Some([0.667, 0.667, 0.763]));
    assert_eq!(factors(vec![("dynamicsSpeedSize", 0.6)], layer_core::BrushTarget::Diameter), Some([1.0, 1.0, 0.827]));
    assert_eq!(factors(vec![], layer_core::BrushTarget::Spacing), Some([0.667, 0.667, 0.763]));
}

#[test]
fn procreate_tilt_leaves_an_upright_pen_alone_and_acts_only_past_procreates_lean() {
    let tilted = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let factor = |target: layer_core::BrushTarget| snap.mappings.iter().find(|m| m.target == target && m.sensor == layer_core::BrushSensor::TiltMagnitude)
            .map(|m| [0.0, 0.6, 1.0].map(|lean| m.output_bias + m.output_scale * m.curve.sample(lean)));
        (snap.diameter, factor(layer_core::BrushTarget::Diameter), factor(layer_core::BrushTarget::Opacity), factor(layer_core::BrushTarget::Aspect))
    };
    let round = |values: [f32; 3]| values.map(|v| (v * 1000.0).round() / 1000.0);
    let (upright_size, ..) = tilted(vec![("maxSize", 0.25)]);
    let (size, grow, fade, flatten) = tilted(vec![("maxSize", 0.25), ("dynamicsTiltSize", 1.0), ("dynamicsTiltOpacity", 1.5), ("dynamicsTiltShapeRoundnessMinimum", 0.2)]);
    let steepest_reach = 1.0 - ((1.0 - 2.0 / std::f32::consts::PI) - 0.19099) / 0.19099;
    assert_eq!(round(grow.unwrap().map(|factor| factor * size)), round([upright_size, upright_size, upright_size + 256.0 * 0.8157 * steepest_reach]));
    assert_eq!(round(fade.unwrap()), round([1.0, 1.0, 1.0 - steepest_reach.sqrt()]));
    assert_eq!(round(flatten.unwrap()), round([1.0, 1.0, 1.0 - 0.8 * steepest_reach]));
    let (_, grow, fade, _) = tilted(vec![("maxSize", 0.25), ("dynamicsTiltSize", 1.0), ("dynamicsTiltOpacity", 1.0), ("dynamicsTiltAngle", 1.0)]);
    assert!(grow.unwrap()[1] > grow.unwrap()[0] && fade.unwrap()[1] < 1.0, "a tilt angle of 1 acts from upright");
    let (_, grow, fade, flatten) = tilted(vec![]);
    assert_eq!((grow, fade, flatten), (None, None, None));
}

#[test]
fn procreate_wet_mix_lays_paint_unless_the_brush_is_only_water() {
    let wet = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        ["dilution", "charge", "attack", "charge_depletion"].map(|key| brush.settings.get(key).map(|v| (v * 1000.0).round() / 1000.0))
    };
    let loaded = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.59), ("dynamicsPressureMix", 0.51), ("dynamicsWetAccumulation", 1.0), ("dynamicsMixSoftening", 0.77), ("plotSpacing", 0.0112)];
    assert_eq!(wet(loaded), [Some(0.975), None, None, None]);
    let watery = vec![("dynamicsMix", 0.95), ("dynamicsLoad", 0.0), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(watery), [Some(1.0), None, None, None]);
    let charged = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.9), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(charged), [Some(0.562), None, None, None]);
    let water = vec![("dynamicsMix", 1.0), ("dynamicsLoad", 0.0), ("dynamicsPressureMix", 0.0), ("plotSpacing", 0.1)];
    assert_eq!(wet(water), [Some(1.0), Some(0.0), Some(0.0), None]);
}

#[test]
fn procreate_preview_size_pressure_and_tilt_become_the_brush_preview() {
    let preview = |fields: Vec<(&'static str, f64)>| {
        let brush = procreate_brush(fields);
        (layer_ui::BrushPreview::read(&brush.settings, layer_ui::BrushPreview::at_size(1.0)), brush.settings.get("size@tilt").copied())
    };
    let (unit, canvas) = (256.0 * 0.8157, layer_ui::PREVIEW_CANVAS[1] as f32 / layer_ui::PROCREATE_PREVIEW_CANVAS[1]);
    let round = |v: f32| (v * 100.0).round() / 100.0;
    let (oil, _) = preview(vec![("maxSize", 3.004), ("minSize", 0.0493), ("previewSize", 0.096), ("previewPressureMinimum", 0.324), ("previewPressureScale", 0.679), ("previewTiltEnabled", 1.0), ("previewTiltAngleOffset", 0.524)]);
    let share = 0.096 / (3.004 / 2.0) + 0.02 * 9.5;
    assert_eq!(round(oil.size), round((0.0493 * unit + (3.004 - 0.0493) * unit * share) * canvas));
    assert_eq!((oil.pressure_min, oil.pressure_scale, oil.tilt_angle), (0.324, 0.679, Some(0.524)));
    let (pencil, _) = preview(vec![("maxSize", 0.041), ("minSize", 0.011), ("previewSize", 1.0)]);
    assert_eq!(round(pencil.size), round(0.041 * unit * canvas), "a small brush previews at its largest size");
    let (plain, _) = preview(vec![]);
    assert_eq!((round(plain.size), plain.pressure_min, plain.pressure_scale, plain.tilt_angle), (round(unit * 0.49 * canvas), 0.0, 1.0, None));
    let (leaning, tilt) = preview(vec![("maxSize", 0.25), ("dynamicsTiltSize", 1.0), ("previewSize", 0.5)]);
    assert_eq!(round(leaning.size * (1.0 - tilt.unwrap())), round(0.25 * unit * 0.69 * canvas), "an upright pen previews at Procreate's size");
}

#[test]
fn procreate_size_sits_within_its_saved_range() {
    let shape = layer_core::tip_masks::encode_tip_png(16, 16, &[200; 256]).unwrap();
    let size = |fields: Vec<(&'static str, f64)>, image: bool| {
        let files: &[(&str, &[u8])] = if image { &[("Shape.png", &shape)] } else { &[] };
        (procreate_brush_with(fields, files).settings["size"] * 1000.0).round() / 1000.0
    };
    let range = |least: f64, most: f64, current: f64| vec![("minSize", least), ("maxSize", most), ("paintSize", current)];
    assert_eq!(size(range(0.25, 1.0, 0.5), true), 160.0);
    assert_eq!(size(range(0.25, 1.0, 0.5), false), 130.512);
    assert_eq!(size(vec![("minSize", 0.25), ("maxSize", 1.0)], true), 256.0);
    assert_eq!(size(range(0.8, 0.5, 0.5), true), 64.0);
    assert_eq!(size(range(0.25, 1.0, 1.0), true), 256.0);
    assert_eq!(size(range(0.0, 0.10357453, 0.0), true), 1.0);
}

#[test]
fn procreate_flow_keeps_its_own_graph_under_any_straight_overall_curve_and_flow_above_full() {
    const STRAIGHT_THREE: &[(f64, f64)] = &[(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)];
    const STRAIGHT_TWO: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 1.0)];
    const TRANSFER: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.326), (1.0, 1.0)];
    let three_point = procreate_brush_with_curves(
        vec![("dynamicsPressureOpacityTransfer", 1.0)],
        &[("dynamicsPressureOverall", STRAIGHT_THREE), ("dynamicsPressureTransferModulationCurve", TRANSFER)],
        &[],
    );
    assert!((pressure_response(&three_point, layer_core::BrushTarget::Flow, 0.478) - 0.326).abs() < 0.02);
    let above_full = procreate_brush_with_curves(
        vec![("dynamicsPressureOpacityTransfer", 1.5)],
        &[("dynamicsPressureOverall", STRAIGHT_TWO), ("dynamicsPressureTransferModulationCurve", TRANSFER)],
        &[],
    );
    assert!((pressure_response(&above_full, layer_core::BrushTarget::Flow, 0.478) - 0.326).abs() < 0.02);
}

#[test]
fn procreate_flow_keeps_its_own_pressure_graph_under_a_straight_overall_curve() {
    use layer_core::BrushTarget::{Diameter, Flow, Opacity};
    const STRAIGHT: &[(f64, f64)] = &[(0.0, 0.0), (1.0, 1.0)];
    const BENT: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.7), (1.0, 1.0)];
    const TRANSFER: &[(f64, f64)] = &[(0.0, 0.0), (0.478, 0.326), (1.0, 1.0)];
    let brush = |amount: f64, overall: Option<&'static [(f64, f64)]>| {
        let curves: Vec<_> = [Some(("dynamicsPressureTransferModulationCurve", TRANSFER)), overall.map(|o| ("dynamicsPressureOverall", o))].into_iter().flatten().collect();
        procreate_brush_with_curves(vec![("dynamicsPressureSize", 1.0), ("dynamicsPressureOpacity", 0.5), ("dynamicsPressureOpacityTransfer", amount)], &curves, &[])
    };
    let own = brush(1.0, Some(STRAIGHT));
    assert!((pressure_response(&own, Flow, 0.478) - 0.326).abs() < 0.02);
    assert!((pressure_response(&own, Diameter, 0.478) - 0.478).abs() < 0.02);
    let expected_op = (1.0f32 - 0.5 * (1.0 - 0.478)).powf(2.5);
    assert!((pressure_response(&own, Opacity, 0.478) - expected_op).abs() < 0.02);
    assert_eq!(brush(0.0, Some(STRAIGHT)).settings.get("flow@pressure"), Some(&0.0));
    assert!((pressure_response(&brush(1.0, None), Flow, 0.478) - 0.326).abs() < 0.02);
    let bent_pts = [[0.0, 0.0], [0.478, 0.7], [1.0, 1.0]];
    let transfer_pts = [[0.0, 0.0], [0.478, 0.326], [1.0, 1.0]];
    let expected_composed = layer_core::curve_value(&transfer_pts, layer_core::curve_value(&bent_pts, 0.478));
    assert!((pressure_response(&brush(1.0, Some(BENT)), Flow, 0.478) - expected_composed).abs() < 0.02);
}

#[test]
fn procreate_opacity_range_eases_flow_and_scales_slider_proportionally() {
    let pair = |fields| {
        let brush = procreate_brush(fields);
        let r = |v: f32| (v * 1000.0).round() / 1000.0;
        (r(brush.settings["opacity"]), r(brush.settings["flow"]))
    };
    assert_eq!(pair(vec![("minOpacity", 0.25), ("maxOpacity", 0.6), ("paintOpacity", 1.0)]), (1.0, 0.279));
    assert_eq!(pair(vec![("minOpacity", 0.25), ("maxOpacity", 0.6), ("paintOpacity", 0.4)]), (0.65, 0.279));
    assert_eq!(pair(vec![("minOpacity", 0.25), ("paintOpacity", 0.9)]), (0.925, 1.0));
    assert_eq!(pair(vec![("minOpacity", 0.8), ("maxOpacity", 0.6), ("paintOpacity", 0.9)]), (1.0, 0.572));
}

#[test]
fn procreate_brushes_without_taper_stay_untapered() {
    let taper = |mut fields: Vec<(&'static str, f64)>| {
        fields.push(("dynamicsPressureSize", 1.0));
        let brush = procreate_brush(fields);
        let base = brush.base_preset().unwrap() as u32;
        layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap().taper
    };
    let zeros = |except: &[&str]| [
        "pencilTaperStartLength", "pencilTaperEndLength", "pencilTaperOpacity", "pencilTaperSize",
        "taperStartLength", "taperEndLength", "taperOpacity", "taperSize",
    ].into_iter().filter(|key| !except.contains(key)).map(|key| (key, 0.0)).collect::<Vec<_>>();
    assert_eq!(taper(zeros(&[])).for_input(false).lengths(), None);
    assert_eq!(taper(zeros(&["taperOpacity"])).for_input(false).lengths(), Some([BrushTaper::AUTO_WIDTHS; 2]));
    let lengths = |length: f64| [zeros(&["pencilTaperStartLength", "taperEndLength"]), vec![("pencilTaperStartLength", length), ("taperEndLength", length)]].concat();
    assert_eq!(taper(lengths(0.2)).for_input(false).lengths(), None);
    assert_eq!(taper(lengths(1.5)).for_input(false).lengths(), Some([BrushTaper::AUTO_WIDTHS; 2]));
    let sizeless = [zeros(&["pencilTaperSize", "taperOpacity", "taperStartLength"]), vec![("pencilTaperSize", 1.0), ("taperOpacity", 1.0), ("taperStartLength", 0.2)]].concat();
    assert_eq!(taper(sizeless).for_input(false).lengths(), None);
    let pencil = [zeros(&["pencilTaperStartLength", "pencilTaperSize"]), vec![("pencilTaperStartLength", 0.2), ("pencilTaperSize", 1.0)]].concat();
    assert_eq!(taper(pencil).mode, TaperMode::Proportional);
}

#[test]
fn clip_studio_random_size_stays_under_the_chosen_size() {
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", ["Limited", "Pressed", "Spray", "Tapered"].iter().zip(1..).map(|(name, id)| vec![SqlValue::Text((*name).into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeEffector BLOB, BrushUseSpray INTEGER, BrushUseIn INTEGER, BrushUseOut INTEGER, BrushInLength REAL)",
            [(1, 0x80, 0, 0), (2, 0x90, 0, 0), (3, 0x80, 1, 0), (4, 0x80, 0, 1)].into_iter().map(|(id, on, spray, ends)| vec![
                SqlValue::Int(id), SqlValue::Real(100.0), SqlValue::Blob(make_effector(on, [50, 0, 0, 60], &[])), SqlValue::Int(spray), SqlValue::Int(ends), SqlValue::Int(ends), SqlValue::Real(20.0),
            ]).collect(),
        ),
    ]);
    let read = read_sut(&db, "random.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let brush = |name: &str| read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
    let range = |name: &str| {
        let brush = brush(name);
        let base = brush.base_preset().unwrap() as u32;
        let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
        let (low, high) = snap.target_range(layer_core::BrushTarget::Diameter);
        ((low * 10.0).round() / 10.0, (high * 10.0).round() / 10.0, snap.shape.size_jitter)
    };
    assert_eq!(range("Limited"), (60.0, 100.0, 0.0));
    assert_eq!(range("Pressed"), (30.0, 100.0, 0.0));
    for kept in ["Spray", "Tapered"] {
        assert!((brush(kept).settings["size_jitter"] - 0.4).abs() < 1e-6 && !brush(kept).settings.contains_key("size@random"), "{kept}");
    }
}

#[test]
fn clip_studio_ribbons_take_their_size_across_the_stroke() {
    let rows = [("Chain", 40, 200, 0.0), ("Wires", 200, 40, 90.0), ("Zipper", 62, 33, 180.0)];
    let pattern = |name: &str| [vec![0u8; 6], utf16le(&format!("0:data:{name}")), vec![0, 0]].concat();
    let strip = |w: u32, h: u32| layer_core::tip_masks::encode_tip_png(w, h, &vec![255; (w * h) as usize]).unwrap();
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Text(row.0.into()), SqlValue::Int(id)]).collect()),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushRibbon INTEGER, BrushRotation REAL)",
            rows.iter().zip(1..).map(|(row, id)| vec![SqlValue::Int(id), SqlValue::Real(30.0), SqlValue::Int(1), SqlValue::Blob(pattern(row.0)), SqlValue::Int(1), SqlValue::Real(row.3)]).collect(),
        ),
        (
            "MaterialFile",
            "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)",
            rows.iter().map(|row| vec![SqlValue::Text(format!("0:data:{}", row.0)), SqlValue::Blob(strip(row.1, row.2))]).collect(),
        ),
    ]);
    let read = read_sut(&db, "ribbons.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    let ribbon = |name: &str| {
        let brush = read.manifest.brushes.iter().find(|b| b.name == name).unwrap();
        ["size", "spacing"].map(|key| brush.settings.get(key).map(|v| (v * 1000.0).round() / 1000.0))
    };
    assert_eq!(ribbon("Chain"), [Some(150.0), Some(1.0)]);
    assert_eq!(ribbon("Wires"), [Some(150.0), Some(1.0)]);
    assert_eq!(ribbon("Zipper"), [Some(30.0), Some(0.532)]);
}

#[test]
fn clip_studio_small_diagonal_ribbons_stay_at_the_smallest_size() {
    let pattern = [vec![0u8; 6], utf16le("0:data:square"), vec![0, 0]].concat();
    let tip = layer_core::tip_masks::encode_tip_png(64, 64, &[255; 64 * 64]).unwrap();
    let db = test_database(&[
        ("Node", "CREATE TABLE Node(NodeName TEXT, NodeVariantID INTEGER)", vec![vec![SqlValue::Text("Diagonal".into()), SqlValue::Int(1)]]),
        (
            "Variant",
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushRibbon INTEGER, BrushRotation REAL)",
            vec![vec![SqlValue::Int(1), SqlValue::Real(0.6), SqlValue::Int(1), SqlValue::Blob(pattern), SqlValue::Int(1), SqlValue::Real(45.0)]],
        ),
        ("MaterialFile", "CREATE TABLE MaterialFile(OriginalPath TEXT, FileData BLOB)", vec![vec![SqlValue::Text("0:data:square".into()), SqlValue::Blob(tip)]]),
    ]);
    let read = read_sut(&db, "diagonal-ribbon.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
    assert_eq!(read.manifest.brushes[0].settings["size"], 0.5);
}

#[test]
fn clip_studio_resized_ribbons_keep_their_fixed_taper_length() {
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
    let base = brush.base_preset().unwrap() as u32;
    let snap = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
    assert_eq!(snap.taper.mode, TaperMode::Fixed);
    assert!((snap.diameter - 150.0).abs() < 1e-3);
    assert!((snap.taper.fixed_widths[0] * snap.diameter - 60.0).abs() < 1e-3, "{}", snap.taper.fixed_widths[0] * snap.diameter);
}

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
    let (max, uniform) = (Some(layer_core::BrushAccumulation::Max as u8 as f32), Some(layer_core::BrushAccumulation::Uniform as u8 as f32));
    assert_eq!(rows.map(|row| overlap(row.0)), [max, uniform, uniform, uniform, uniform, uniform]);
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
    let base = first.base_preset().unwrap() as u32;
    let snap = layer_ui::ToolMemory::configured_for_export(base, &first.settings, &first.colors, &first.curves, first.images(), first.brush_type).unwrap();
    let quarter = |k: usize| (read.manifest.brushes[k].settings["angle"] - std::f32::consts::FRAC_PI_2).abs() < 1e-6;
    assert_eq!((first.settings.get("angle_follow"), quarter(0), snap.shape.rotation_jitter), (Some(&1.0), true, 0.25));
    assert_eq!((jitter(1), jitter(2), jitter(3), jitter(4)), (Some(0.5), None, Some(0.5), Some(0.5)));
    assert_eq!((quarter(2), quarter(3), read.manifest.brushes[4].settings["angle"].abs() < 1e-6), (true, true, true));
}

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
    assert_eq!(spray("Stale"), [Some(30.0), Some(0.333), Some(0.333), Some(2.0), None, None]);
    assert_eq!(spray("Edge"), [Some(30.0), Some(0.333), Some(0.333), Some(10.5), Some(1.0), None]);
    assert_eq!(spray("Past")[0], Some(40.0));
    assert_eq!(spray("Linked")[0], Some(48.0));
    assert_eq!(spray("Pressure")[0], Some(40.0));
    assert_eq!(spray("Wide")[0], Some(40.0));
    assert_eq!(spray("Thick"), spray("Split"));
    let thick = read.manifest.brushes.iter().find(|b| b.name == "Thick").unwrap();
    assert_eq!((thick.settings.get("roundness"), curve_keys(thick)), (Some(&0.5), vec!["roundness@random"]));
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
        let base = brush.base_preset().unwrap() as u32;
        layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap().taper.for_input(false).lengths()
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
        let base = brush.base_preset().unwrap() as u32;
        layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap().rendering.blend_mode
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
fn clip_studio_sub_colour_blends_with_the_secondary_colour() {
    let random = |on: u32, least: u32| SqlValue::Blob(make_effector(on, [0, 0, 0, least], &[]));
    let secondary = |db: Vec<u8>| {
        let read = read_sut(&db, "sub.sut", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap();
        read.manifest.brushes.iter().map(|b| ["stamp_secondary_jitter", "stroke_secondary_jitter", "stroke_hue_jitter"].map(|k| b.settings.get(k).copied())).collect::<Vec<_>>()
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
fn writing_a_brush_file_picks_the_version_its_brushes_need() {
    let file = serde_json::json!({"format": "capy.brushes", "version": 2, "kind": "pack", "brushes": [{
        "uid": PortableId::random(), "base": "builtin:Paintbrush", "name": "Plain", "second_tip": null}]});
    let manifest = layer_ui::brush_pack::parse_manifest_strict(&serde_json::to_vec(&file).unwrap()).unwrap();
    assert_eq!(manifest.version, 2);
    let mut written = Vec::new();
    write_capybrushes(&mut written, &manifest, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let mut budget = BrushJobBudget::for_process();
    let read = read_capybrushes(&mut Cursor::new(written), &mut budget, &AtomicBool::new(false)).unwrap();
    assert_eq!(read.manifest.version, 1);
}

#[test]
fn fuzz_smoke_mutated_and_truncated_brush_files_never_panic() {
    let cancel = AtomicBool::new(false);
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name: "Seed".into(), set: None, settings: BTreeMap::new(), colors: BTreeMap::new(),
        curves: BTreeMap::new(), tip: Some(SavedBrushTip::Round), second_tip: None, texture: None, brush_type: None, meta: None,
    });
    let mut capy_seed = Vec::new();
    write_capybrushes(&mut capy_seed, &manifest, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
    let abr_seed = export_abr(&manifest, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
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
    use super::sut::{collect_ordered_nodes, lookup_cached, pattern_keys};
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
    assert!(imported.notes.contains(&BrushImportNote::AbrWetEdgesLeftOff));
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
    assert!((sb.settings["dilution"] - 0.60).abs() < 1e-5);
    assert!((sb.settings["charge"] - 0.40).abs() < 1e-5);
    assert!((sb.settings["pull"] - 0.75).abs() < 1e-5);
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
    assert!(parsed.notes.contains(&BrushImportNote::AbrDualBrushFirstTipOnly));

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
        BrushImportNote::AbrDamagedSections { file: "a.abr".into() },
        BrushImportNote::AbrUnsupportedDynamics,
        BrushImportNote::AbrBristleTipsRound,
        BrushImportNote::AbrColorPurityLeftOff,
        BrushImportNote::AbrDualBrushFirstTipOnly,
        BrushImportNote::AbrWetEdgesLeftOff,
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
        BrushImportNote::SutBrushLimit { limit: 256 },
        BrushImportNote::ProcreateDamagedBrushes { count: 1 },
        BrushImportNote::ProcreateDamagedBrushes { count: 3 },
        BrushImportNote::ProcreateUnsupportedVersions { count: 1 },
        BrushImportNote::ProcreateUnsupportedVersions { count: 2 },
        BrushImportNote::ProcreateStockAssetsReplaced,
        BrushImportNote::ProcreateDamagedImages,
        BrushImportNote::ProcreateDualBrushFirstOnly,
        BrushImportNote::ProcreateMaterialsLeftOut,
        BrushImportNote::ProcreateWetMixApproximate,
        BrushImportNote::ProcreateEdgesLeftOut,
        BrushImportNote::ProcreateBrushLimit { limit: 256 },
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

    let res = read_brush_file(&mut Cursor::new(&brushset), "renamed.zip", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(res.manifest.name.as_deref(), Some("Studio & Oils"));
    assert_eq!(res.manifest.sets.len(), 1);
    assert_eq!(res.manifest.sets[0].name, "Studio & Oils");
    assert_eq!(res.manifest.brushes.len(), 2);
    assert_eq!(res.manifest.brushes[0].name, "Bristle Stand-In");
    assert_eq!(res.manifest.brushes[1].name, "Oil Mix");

    let sb = &res.manifest.brushes[0];
    assert_eq!(sb.tip, Some(SavedBrushTip::Image { asset: BRISTLE_LINES_TIP_ASSET.into() }));
    assert_eq!(sb.texture, Some(SavedBrushTexture::Image { asset: paper_asset_id("canvas") }));
    assert_eq!(sb.settings.get("dilution"), None);
    assert_eq!(sb.settings.get("color_mixing"), None);
    assert_eq!(sb.settings.get("blend_mode"), Some(&(BrushBlendMode::Darken as u8 as f32)));
    assert_eq!(sb.settings.get("overlap"), Some(&(BrushAccumulation::Flow as u8 as f32)));

    let wb = &res.manifest.brushes[1];
    assert!((wb.settings["size"] - 64.0).abs() < 1e-4);
    assert_eq!(wb.settings.get("dilution").map(|v| (v * 1000.0).round() / 1000.0), Some(0.266));
    assert_eq!(["charge", "attack", "charge_depletion"].map(|key| wb.settings.get(key)), [None; 3]);
    assert_eq!(wb.settings.get("pull"), Some(&0.7));
    assert_eq!(wb.settings.get("blur"), Some(&0.3));
    assert_eq!(wb.settings.get("wetness_jitter"), Some(&0.15));
    assert_eq!(wb.settings.get("color_mixing"), Some(&(layer_core::ColorMixSpace::Classic as u8 as f32)));
    assert_eq!(wb.settings.get("blend_mode"), Some(&(BrushBlendMode::Behind as u8 as f32)));
    assert_eq!(wb.settings.get("overlap"), Some(&(BrushAccumulation::Gradual as u8 as f32)));
    assert_eq!(wb.settings.get("alpha_threshold"), Some(&0.35));
    assert_eq!(wb.settings.get("wet_edge"), Some(&0.4));
    assert_eq!(wb.settings.get("grain_placement"), Some(&(GrainPlacement::PerStroke as u8 as f32)));
    assert_eq!(wb.settings.get("grain_mode"), Some(&(GrainBlendMode::Height as u8 as f32)));
    assert_eq!(wb.settings.get("grain_invert"), Some(&1.0));
    assert_eq!(wb.settings.get("taper"), Some(&(TaperMode::Proportional as u8 as f32)));
    assert!(wb.curves.contains_key(&PenInput::Pressure.into()));
    assert_eq!(wb.meta.as_ref().and_then(|m| m.maker.as_deref()), Some("Atelier Pro"));
    let Some(SavedBrushTip::Image { asset: tip_asset }) = &wb.tip else { panic!("embedded tip expected") };
    let tip_id = tip_id_from_asset(tip_asset).unwrap();
    let (_, _, decoded_tip) = decode_tip_png(res.assets.get(&(BrushAssetKind::Tip, tip_id.to_string())).unwrap()).unwrap();
    assert_eq!(decoded_tip[0], 35);
    assert_eq!(decoded_tip[1], 215);

    assert!(res.notes.contains(&BrushImportNote::ProcreateStockAssetsReplaced));
    assert!(res.notes.contains(&BrushImportNote::ProcreateDualBrushFirstOnly));
    assert!(res.notes.contains(&BrushImportNote::ProcreateMaterialsLeftOut));
    assert!(res.notes.contains(&BrushImportNote::ProcreateWetMixApproximate));
    assert!(res.notes.contains(&BrushImportNote::ProcreateEdgesLeftOut));

    let single = build_zip(&[("Brush.archive", &stock_archive, 0, stock_archive.len() as u64)]);
    assert_eq!(classify_prefix(&single, "single.zip"), PrefixClass::BrushArchive);
    let one = read_brush_file(&mut Cursor::new(&single), "single.brush", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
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
    let capped = read_procreate(&mut Cursor::new(&huge), "huge.brushset", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    assert_eq!(capped.manifest.brushes.len(), 256);
    assert!(capped.notes.contains(&BrushImportNote::ProcreateBrushLimit { limit: 256 }));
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
    let base = brush.base_preset().unwrap() as u32;
    let snapshot = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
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
        let read = read_brush_file(&mut Cursor::new(&zip), "one.brush", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
        read.manifest.brushes.into_iter().next().unwrap()
    };

    let fading = procreate(vec![
        ("dynamicsFalloff", PVal::Real(0.1)),
        ("plotSmoothing", PVal::Real(0.0)),
        ("plotMovingAverageStabilization", PVal::Real(0.0)),
        ("grainDepth", PVal::Real(0.5)),
        ("textureBrightness", PVal::Real(0.0)),
        ("textureContrast", PVal::Real(0.0)),
    ]);
    let opacity_after = |brush: &PackBrush, length: f32| {
        let gap = (brush.settings["size"] * brush.settings.get("spacing").copied().unwrap_or(1.0).max(0.005)).max(0.25);
        let progress = length / gap / brush.settings["fade_steps"];
        assert!(progress <= 1.0, "{length} px lies past the fade");
        fade_multiplier(brush, layer_core::BrushTarget::Opacity, progress)
    };
    assert!((opacity_after(&fading, 0.0) - 1.0).abs() < 1e-4);
    let faint = procreate(vec![("dynamicsFalloff", PVal::Real(0.043)), ("plotSpacing", PVal::Real(0.005))]);
    for (brush, length, procreate) in [(&fading, 2_200.0, 0.594), (&fading, 17_600.0, 0.189), (&fading, 33_000.0, 0.0), (&faint, 4_000.0, 0.788)] {
        let opacity = opacity_after(brush, length);
        assert!((opacity - procreate).abs() < 0.02, "{length} px: {opacity} against {procreate}");
    }
    assert_eq!(fading.settings.get("smoothing_strength"), Some(&0.0));
    assert_eq!(fading.settings.get("grain_brightness"), Some(&0.0));
    assert_eq!(fading.settings.get("grain_contrast"), Some(&0.0));

    let smoothed = procreate(vec![("plotSmoothing", PVal::Real(0.0)), ("plotFFTSmoothingAmount", PVal::Real(0.3))]);
    assert!((smoothed.settings["smoothing_strength"] - 0.3).abs() < 1e-6);
    let unset = procreate(vec![("grainDepth", PVal::Real(0.5)), ("textureContrast", PVal::Real(0.4))]);
    assert_eq!(unset.settings.get("smoothing_strength"), None);
    assert!(unset.curves.is_empty());
    assert_eq!(unset.settings.get("grain_brightness"), Some(&0.0));
    assert!((unset.settings["grain_contrast"] - 0.4).abs() < 1e-6);

    let pat = PsdPattern {
        mode: 1, width: 8, height: 8, name: "Paper".into(), id: "pat-paper".into(), palette: None, depth: 8,
        channels: vec![vec![128; 64]], alpha: None,
    };
    let round = |name: &str| Descriptor::new("brushPreset")
        .with("Nm  ", txt(name))
        .with("Brsh", Value::Descriptor(Descriptor::new("computedBrush").with("Dmtr", unit_f(b"#Pxl", 30.0)).with("Hrdn", unit_f(b"#Prc", 90.0))));
    let photoshop_fade = round("Fade")
        .with("useTipDynamics", Value::Boolean(true))
        .with("szVr", Value::Descriptor(Descriptor::new("brVr").with("bVTy", Value::Integer(1)).with("fStp", Value::Integer(40)).with("Mnm ", unit_f(b"#Prc", 0.0))))
        .with("useTexture", Value::Boolean(true))
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("pat-paper"))))
        .with("toolOptions", Value::Descriptor(Descriptor::new("PbTl").with("smoothing", Value::Boolean(false)).with("smoothingValue", unit_f(b"#Prc", 60.0))));
    let photoshop_smooth = round("Smooth")
        .with("toolOptions", Value::Descriptor(Descriptor::new("PbTl").with("smoothing", Value::Boolean(true)).with("smoothingValue", unit_f(b"#Prc", 60.0))));
    let abr = write_v6_folders(2, &[], &[pat], &[photoshop_fade, photoshop_smooth, round("Bare")], &[vec![], vec![], vec![]], true).unwrap();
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
    let base = brush.base_preset().unwrap() as u32;
    let snapshot = layer_ui::ToolMemory::configured_for_export(base, &brush.settings, &brush.colors, &brush.curves, brush.images(), brush.brush_type).unwrap();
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
    let procreate = read_brush_file(&mut Cursor::new(&zip), "steep.brush", None, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap().manifest;
    for manifest in [clip, procreate] {
        let saved = layer_ui::brush_pack::parse_manifest_strict(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        assert!((pressure_response(&saved.brushes[0], layer_core::BrushTarget::Diameter, 1.0) - 1.0).abs() < 1e-3);
    }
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
    assert_eq!(read.manifest.version, layer_ui::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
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
        let read = read_brush_file(&mut Cursor::new(&zip), "one.brush", None, &mut BrushJobBudget::for_process(), &cancel).unwrap();
        (read.manifest.version, read.manifest.brushes.into_iter().next().unwrap())
    };
    let overall = [(0.0, 0.0), (0.5, 0.6), (1.0, 1.0)];
    let (version, own_size) = procreate([0.9, 0.0], &[
        ("dynamicsPressureOverall", &overall), ("dynamicsPressureSizeCurve", &firm), ("dynamicsPressureOpacityCurve", &soft),
    ]);
    assert_eq!(version, layer_ui::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
    assert_eq!(curve_keys(&own_size), ["pressure", "size@pressure"]);
    assert!((pressure_response(&own_size, Diameter, 0.5) - 0.84).abs() < 0.02);

    let (_, split) = procreate([0.9, 0.7], &[("dynamicsPressureSizeCurve", &firm), ("dynamicsPressureOpacityCurve", &soft)]);
    assert_eq!(curve_keys(&split), ["opacity@pressure", "size@pressure"]);
    assert!((pressure_response(&split, Diameter, 0.5) - 0.8).abs() < 0.02);
    assert!((pressure_response(&split, Opacity, 0.5) - 0.44_f32.powf(2.5)).abs() < 0.02);

    let (version, matching) = procreate([0.9, 0.7], &[("dynamicsPressureSizeCurve", &firm), ("dynamicsPressureOpacityCurve", &firm)]);
    assert_eq!(version, layer_ui::brush_pack::BRUSH_ARCHIVE_SETTING_CURVE_VERSION);
    assert_eq!(curve_keys(&matching), ["opacity@pressure", "size@pressure"]);
    assert!((pressure_response(&matching, Diameter, 0.5) - 0.8).abs() < 0.02);
    assert!((pressure_response(&matching, Opacity, 0.5) - 0.86_f32.powf(2.5)).abs() < 0.02);

    let (_, untouched_size) = procreate([0.9, 0.0], &[("dynamicsPressureOverall", &overall), ("dynamicsPressureSizeCurve", &[(0.0, 0.0), (1.0, 1.0)])]);
    assert_eq!(curve_keys(&untouched_size), ["pressure"], "a straight Size curve follows the overall curve");
    let (_, untouched_overall) = procreate([0.9, 0.0], &[("dynamicsPressureOverall", &[(0.0, 0.0), (1.0, 1.0)]), ("dynamicsPressureSizeCurve", &firm)]);
    assert_eq!(curve_keys(&untouched_overall), ["pressure"], "a straight overall curve leaves Size's curve shared");

    let (_, opacity_only) = procreate([0.0, 0.7], &[("dynamicsPressureOpacityCurve", &soft)]);
    assert_eq!(curve_keys(&opacity_only), ["opacity@pressure"], "without Overall only Size's curve is shared");

    let (_, size_only) = procreate([0.9, 0.7], &[("dynamicsPressureSizeCurve", &firm)]);
    assert_eq!(curve_keys(&size_only), ["opacity@pressure", "size@pressure"]);
    assert!((pressure_response(&size_only, Opacity, 0.5) - 0.65_f32.powf(2.5)).abs() < 0.02);
}

#[test]
fn procreate_rotation_precedence_prefers_azimuth_then_rotation_then_roll() {
    let follow = |fields| procreate_brush(fields).settings.get("angle_follow").copied();
    assert_eq!(follow(vec![("shapeAzimuth", 1.0), ("shapeRotation", 1.0), ("shapeRoll", 1.0)]), Some(2.0));
    assert_eq!(follow(vec![("shapeRotation", 1.0), ("shapeRoll", 1.0)]), Some(1.0));
    assert_eq!(follow(vec![("shapeRollMode", 1.0), ("shapeRoll", 1.0)]), Some(1.0));
    assert_eq!(follow(vec![("shapeRoll", 1.0)]), Some(3.0));
    assert_eq!(follow(vec![]), Some(0.0));
}

#[test]
fn procreate_spacing_offset_speed_spacing_and_radial_scatter_import_cleanly() {
    let tight = procreate_brush(vec![
        ("plotSpacingVersion", 1.0),
        ("plotSpacing", 0.0004),
        ("plotSpacingJitter", 0.0),
        ("plotSpacingSpeed", 0.5),
    ]);
    assert_eq!(tight.settings.get("spacing_offset_px"), Some(&0.5));
    assert!((tight.settings["spacing"] - 0.0083 * 1.5).abs() < 1e-4);
    assert!((tight.settings["spacing@speed"] - (0.5 / 1.5)).abs() < 1e-3);

    let floored = procreate_brush(vec![("plotSpacing", 0.001)]);
    assert!((floored.settings["spacing"] - 0.0083).abs() < 1e-5);
    assert_eq!(floored.settings.get("spacing_offset_px"), Some(&0.5));

    let spaced = procreate_brush(vec![("plotSpacing", 0.5)]);
    assert!((spaced.settings["spacing"] - 0.5).abs() < 1e-5);
    let expected_offset = 0.5 + (0.5 - 0.0083) / std::f32::consts::SQRT_2;
    assert!((spaced.settings["spacing_offset_px"] - expected_offset).abs() < 1e-4);

    let scattered = procreate_brush(vec![("plotJitter", 0.8), ("plotJitterLongitudinal", 0.3)]);
    assert_eq!(scattered.settings.get("scatter_across"), Some(&0.4));
    assert_eq!(scattered.settings.get("scatter_along"), Some(&0.15));
    assert_eq!(scattered.settings.get("scatter_radial"), Some(&1.0));
    assert_eq!(scattered.settings.get("scatter_bias"), Some(&0.5));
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
    let base = brush.base_preset().unwrap() as u32;
    let snap = layer_ui::ToolMemory::configured_for_export(
        base,
        &brush.settings,
        &brush.colors,
        &brush.curves,
        brush.images(),
        brush.brush_type,
    )
    .unwrap();
    let unit = 256.0 * 0.8157;
    assert_eq!(brush.settings.get("minimum_size"), None);
    assert_eq!(brush.settings.get("maximum_size"), None);
    assert_eq!(snap.rendering.wet_edge, 0.35);
    assert_eq!(snap.rendering.burnt_edge, 0.25);
    assert_eq!(snap.stabilization.pressure_smoothing, 0.15);
    assert_eq!(brush.settings.get("opacity@pressure"), None);
    let preview = layer_ui::BrushPreview::read(&brush.settings, layer_ui::BrushPreview::at_size(1.0));
    assert_eq!(preview.tilt_angle, Some(-0.675));
    assert!(!preview.wet_mix);
    let share = (0.3_f32 * 0.8 + 0.02 * 9.5 + 0.3).clamp(0.0, 1.0);
    let canvas = layer_ui::PREVIEW_CANVAS[1] as f32 / layer_ui::PROCREATE_PREVIEW_CANVAS[1];
    let expected_size = (0.1 * unit + (2.0 - 0.1) * unit * share) * canvas;
    assert!((preview.size - expected_size).abs() < 0.1, "preview size {} vs {}", preview.size, expected_size);
}
