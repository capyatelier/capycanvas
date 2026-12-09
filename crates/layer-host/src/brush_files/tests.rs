use super::sqlite::{Value as SqlValue, test_database};
use super::*;
use layer_core::authored::PortableId;
use layer_core::tip_masks::{decode_tip_png, tip_id_from_asset};
use layer_core::{BrushBlendMode, BrushTipOrder, DefaultBrushPreset, GrainBlendMode, GrainPlacement, TaperMode};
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
        .with("Txtr", Value::Descriptor(Descriptor::new("Ptrn").with("Idnt", txt("gone-pat"))));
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
        colors: BTreeMap::new(), curves: BTreeMap::from([(PenInput::Pressure, vec![[0.0, 0.0], [0.5, 0.8], [1.0, 1.0]])]),
        tip: Some(SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_id) }),
        texture: None, brush_type: None, meta: None,
    });
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Pencil),
        name: "Dry Pencil".into(), set: Some(PortableSetRef::Own(set_uid)), settings: BTreeMap::new(),
        colors: BTreeMap::new(), curves: BTreeMap::new(), tip: None, texture: None, brush_type: None, meta: None,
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
            "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushSizeUnit INTEGER, BrushHardness REAL, BrushInterval REAL, BrushAutoIntervalType INTEGER, BrushThickness REAL, BrushUsePatternImage INTEGER, BrushPatternImageArray BLOB, BrushSizeEffector BLOB, BrushUseIn INTEGER, BrushInLength REAL, BrushInLengthUnit INTEGER, BrushInOutType INTEGER, BrushInOutTarget BLOB, BrushUseSpray INTEGER, BrushSpraySize REAL, BrushSpraySizeUnit INTEGER, BrushSprayDensity INTEGER, BrushSprayBias INTEGER, TextureImage BLOB, TextureDensity REAL, TextureCompositeMode INTEGER, TextureForPlot INTEGER)",
            vec![
                vec![
                    SqlValue::Int(10), SqlValue::Real(2.0), SqlValue::Int(2), SqlValue::Real(80.0), SqlValue::Real(15.0), SqlValue::Int(0), SqlValue::Real(140.0),
                    SqlValue::Int(1), SqlValue::Blob(pat_blob), SqlValue::Blob(make_effector(0x10, [20, 100, 0, 0], &[(0.0, 0.0), (0.5, 0.8), (1.0, 1.0)])),
                    SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Blob(make_taper_targets(&[(1001, 1, 75)])),
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Blob(tex_blob), SqlValue::Real(50.0), SqlValue::Int(4), SqlValue::Int(1),
                ],
                vec![
                    SqlValue::Int(11), SqlValue::Real(40.0), SqlValue::Int(0), SqlValue::Real(90.0), SqlValue::Real(20.0), SqlValue::Int(0), SqlValue::Real(100.0),
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null,
                    SqlValue::Int(1), SqlValue::Real(10.0), SqlValue::Int(0), SqlValue::Int(0), SqlValue::Blob(make_taper_targets(&[(1001, 0, 100)])),
                    SqlValue::Int(1), SqlValue::Real(8.0), SqlValue::Int(0), SqlValue::Int(12), SqlValue::Int(50),
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                ],
                vec![
                    SqlValue::Int(12), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                ],
                vec![
                    SqlValue::Int(13), SqlValue::Real(20.0), SqlValue::Int(0), SqlValue::Real(50.0), SqlValue::Real(10.0), SqlValue::Int(0), SqlValue::Real(100.0),
                    SqlValue::Int(1), SqlValue::Blob(pat_missing), SqlValue::Null,
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Int(0), SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
                    SqlValue::Null, SqlValue::Null, SqlValue::Null, SqlValue::Null,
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
    assert!(gpen.curves.contains_key(&PenInput::Pressure));
    assert!(matches!(gpen.tip, Some(SavedBrushTip::Image { .. })));

    let spray = &at_default.manifest.brushes[1];
    assert_eq!(spray.settings.get("size"), Some(&8.0));
    assert_eq!(spray.settings.get("count"), Some(&12.0));
    assert_eq!(spray.settings.get("scatter_bias"), Some(&0.5));
    assert!(!spray.settings.contains_key("taper"));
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
fn fuzz_smoke_mutated_and_truncated_brush_files_never_panic() {
    let cancel = AtomicBool::new(false);
    let mut manifest = BrushArchiveManifest::empty(BrushArchiveKind::Pack);
    manifest.brushes.push(PackBrush {
        uid: PortableId::random(), base: PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush),
        name: "Seed".into(), set: None, settings: BTreeMap::new(), colors: BTreeMap::new(),
        curves: BTreeMap::new(), tip: Some(SavedBrushTip::Round), texture: None, brush_type: None, meta: None,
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
        .with("Brsh", Value::Descriptor(tip))
        .with("Wtdg", Value::Boolean(true))
        .with("toolOptions", Value::Descriptor(tool_opts));
    let abr = write_v6_folders(2, &[], &[], &[preset], &[vec![]], true).unwrap();
    let imported = read_abr(&abr, "mixer.abr", &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let b = &imported.manifest.brushes[0];
    assert_eq!(b.settings.get("dilution"), Some(&0.45));
    assert_eq!(b.settings.get("charge"), Some(&0.70));
    assert_eq!(b.settings.get("pull"), Some(&0.60));
    assert_eq!(b.settings.get("wetness_jitter"), Some(&0.35));
    assert!(imported.notes.contains(&BrushImportNote::AbrWetEdgesLeftOff));
    assert!(!imported.notes.contains(&BrushImportNote::AbrTipNoiseLeftOff));

    let u_root = vec![1, 1, 1, 1];
    let u_b1 = vec![2, 2, 2, 2];
    let sut_db = test_database(&[
        ("Manager", "CREATE TABLE Manager(RootUuid BLOB)", vec![vec![SqlValue::Blob(u_root.clone())]]),
        ("Node", "CREATE TABLE Node(NodeUuid BLOB, NodeName TEXT, NodeVariantID INTEGER, NodeFirstChildUuid BLOB, NodeNextUuid BLOB)", vec![
            vec![SqlValue::Blob(u_root), SqlValue::Text("Root".into()), SqlValue::Int(0), SqlValue::Blob(u_b1.clone()), SqlValue::Blob(vec![0])],
            vec![SqlValue::Blob(u_b1), SqlValue::Text("Running Oil".into()), SqlValue::Int(1), SqlValue::Blob(vec![0]), SqlValue::Blob(vec![0])],
        ]),
        ("Variant", "CREATE TABLE Variant(VariantID INTEGER, BrushSize REAL, BrushUseWaterColor INTEGER, BrushMixColor REAL, BrushMixColorExtension REAL, BrushWaterColor INTEGER, BrushBlur REAL, BrushColorMixingMode INTEGER)", vec![
            vec![SqlValue::Int(1), SqlValue::Real(64.0), SqlValue::Int(1), SqlValue::Real(40.0), SqlValue::Real(75.0), SqlValue::Int(1), SqlValue::Real(30.0), SqlValue::Int(1)],
        ]),
    ]);
    let sut = read_sut(&sut_db, "oil.sut", Some(300.0), &mut BrushJobBudget::for_process(), &cancel).unwrap();
    let sb = &sut.manifest.brushes[0];
    assert!((sb.settings["dilution"] - 0.60).abs() < 1e-5);
    assert!((sb.settings["charge"] - 0.40).abs() < 1e-5);
    assert!((sb.settings["pull"] - 0.75).abs() < 1e-5);
    assert!((sb.settings["blur"] - 0.30).abs() < 1e-5);
    assert_eq!(sb.settings.get("color_mixing"), Some(&(ColorMixSpace::Paint as u8 as f32)));
}

#[test]
fn brush_import_notes_and_refusals_localize_on_sheet() {
    use layer_ui::brush_library::{BrushLibrarySheetView, ResolvedLibrary};
    use layer_ui::brush_pack::{
        ImportFileSummary, StagedBrushImport, build_import_file_summary,
    };
    use layer_ui::paper_library::BrushAssetCapacity;
    use layer_ui::{Localizer, Platform, UiLanguage, UiSession, new_drawing};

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
    let doc = new_drawing(32, 32, &ja).unwrap();
    let mut session = UiSession::new_localized(
        crate::Renderer::default(),
        doc,
        [256, 256],
        Platform::Gtk,
        ja.clone(),
    )
    .unwrap();
    let tools = session.editing_state().tools;
    let resolved = ResolvedLibrary::of(&tools);
    let mut next_swatch = 0;
    let (summary, previews) = build_import_file_summary(
        (7, &mut next_swatch),
        0,
        "damaged.abr".into(),
        &parsed.manifest,
        None,
        (&tools, &resolved, &ja),
    );
    let summary = summary.with_notes(parsed.notes.clone());
    let broken = ImportFileSummary::unreadable("broken.abr".into(), refused);
    session.open_brush_import_sheet(StagedBrushImport {
        token: 7,
        files: vec![summary, broken],
        capacity: BrushAssetCapacity {
            used_entries: 0,
            max_entries: 1024,
            used_bytes: 0,
            max_bytes: 256 << 20,
        },
        mixed_other_files: false,
        preview_brushes: previews,
        preview_assets: Vec::new(),
    });
    let view = session
        .state()
        .brush_settings
        .as_ref()
        .and_then(|v| v.library.as_deref())
        .expect("Brush Library view should be open");
    let Some(BrushLibrarySheetView::Import { files, .. }) = view.sheet.as_ref() else {
        panic!("expected Import sheet");
    };
    assert_eq!(files.len(), 2);
    let expected_ja_notes: Vec<String> = parsed.notes.iter().map(|n| n.message(&ja)).collect();
    let expected_en_notes: Vec<String> = parsed.notes.iter().map(|n| n.message(&en)).collect();
    assert_eq!(files[0].notes, expected_ja_notes);
    for (rendered, english) in files[0].notes.iter().zip(&expected_en_notes) {
        assert_ne!(rendered, english, "import note stayed raw English");
    }
    assert_eq!(files[1].unreadable_reason, Some(refused.message(&ja)));
    assert_ne!(files[1].unreadable_reason, Some(refused.message(&en)));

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
