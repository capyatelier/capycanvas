use super::{check_cancelled, manifest_refusal, BrushJobBudget, ReadBrushes};
use layer_core::package::archive::{crc32, write_archive, Directory, InputMember, BRUSHES_MIMETYPE};
use layer_ui::brush_pack::{
    canonical_asset_path, parse_manifest_strict, BrushArchiveManifest, BrushImportNote,
    BrushImportRefusal, PackAsset, MAX_BRUSH_ARCHIVE_ENTRIES, MAX_BRUSH_ARCHIVE_METADATA,
};
use layer_ui::paper_library::{sha256_hex, stored_paper, stored_tip, BrushAssetKind, BRUSH_ASSET_BYTES};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug)]
pub struct ReadBrushArchive {
    pub manifest: BrushArchiveManifest,
    pub assets: BTreeMap<(BrushAssetKind, String), Vec<u8>>,
    pub notes: Vec<BrushImportNote>,
    pub imported: ReadBrushes,
}

pub(super) fn read_archive_manifest<R: Read + Seek>(
    input: &mut R, budget: Option<&mut BrushJobBudget>,
) -> Result<(Directory, BrushArchiveManifest), BrushImportRefusal> {
    let dir = Directory::read_with_mimetype(input, BRUSHES_MIMETYPE, MAX_BRUSH_ARCHIVE_ENTRIES, MAX_BRUSH_ARCHIVE_METADATA as u64)
        .map_err(|_| BrushImportRefusal::Unreadable)?;
    let member = dir.member("manifest.json").cloned().ok_or(BrushImportRefusal::DamagedFile)?;
    if let Some(budget) = budget { budget.charge_bytes(member.length)?; }
    let bytes = dir.read_member(input, &member, MAX_BRUSH_ARCHIVE_METADATA).map_err(|_| BrushImportRefusal::DamagedFile)?;
    let manifest = parse_manifest_strict(&bytes).map_err(manifest_refusal)?;
    Ok((dir, manifest))
}

pub fn write_capybrushes(
    output: &mut impl Write, manifest: &BrushArchiveManifest, mut load_asset_png: impl FnMut(BrushAssetKind, &str) -> Result<Vec<u8>, BrushImportRefusal>,
) -> Result<(), BrushImportRefusal> {
    let required = manifest.required_assets();
    let mut final_manifest = manifest.clone();
    final_manifest.assets.clear();
    final_manifest.canonicalize();
    final_manifest.version = final_manifest.required_version();
    let (mut asset_blobs, mut total_png_bytes) = (Vec::with_capacity(required.len()), 0u64);
    for (kind, id) in required {
        let png = load_asset_png(kind, &id)?;
        match kind {
            BrushAssetKind::Tip => { stored_tip(&id, &png).map_err(|_| BrushImportRefusal::InvalidImage)?; }
            BrushAssetKind::Texture => { stored_paper(&id, &png).map_err(|_| BrushImportRefusal::InvalidImage)?; }
        }
        total_png_bytes = total_png_bytes.checked_add(png.len() as u64).ok_or(BrushImportRefusal::TooManyAssets)?;
        if total_png_bytes > BRUSH_ASSET_BYTES { return Err(BrushImportRefusal::TooManyAssets); }
        let path = canonical_asset_path(kind, &id);
        final_manifest.assets.push(PackAsset { kind, id, path: path.clone(), sha256: sha256_hex(&png), bytes: png.len() as u64 });
        asset_blobs.push((path, png));
    }
    final_manifest.validate().map_err(manifest_refusal)?;
    let manifest_bytes = serde_json::to_vec(&final_manifest).map_err(|_| BrushImportRefusal::DamagedFile)?;
    if manifest_bytes.len() > MAX_BRUSH_ARCHIVE_METADATA { return Err(BrushImportRefusal::TooManyAssets); }
    let (mut mime_reader, mut manifest_reader) = (Cursor::new(BRUSHES_MIMETYPE), Cursor::new(manifest_bytes.as_slice()));
    let mut asset_readers: Vec<_> = asset_blobs.into_iter().map(|(p, b)| (p, b.len() as u64, crc32(&b), Cursor::new(b))).collect();
    let mut members = Vec::with_capacity(2 + asset_readers.len());
    members.push(InputMember { name: "mimetype", length: BRUSHES_MIMETYPE.len() as u64, crc32: crc32(BRUSHES_MIMETYPE), input: &mut mime_reader });
    members.push(InputMember { name: "manifest.json", length: manifest_bytes.len() as u64, crc32: crc32(&manifest_bytes), input: &mut manifest_reader });
    for (path, length, crc, reader) in &mut asset_readers {
        members.push(InputMember { name: path.as_str(), length: *length, crc32: *crc, input: reader });
    }
    write_archive(output, &mut members, MAX_BRUSH_ARCHIVE_METADATA).map_err(|_| BrushImportRefusal::Unreadable)
}

pub fn read_capybrushes<R: Read + Seek>(input: &mut R, budget: &mut BrushJobBudget, cancelled: &AtomicBool) -> Result<ReadBrushArchive, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    if input.seek(SeekFrom::End(0)).map_err(|_| BrushImportRefusal::Unreadable)? > budget.max_bytes { return Err(BrushImportRefusal::MemoryBudget); }
    let (dir, manifest) = read_archive_manifest(input, Some(budget))?;
    check_cancelled(cancelled)?;
    budget.charge_brushes(manifest.brushes.len())?;
    let mut expected_paths = BTreeSet::from(["mimetype".to_string(), "manifest.json".to_string()]);
    let mut total_png_bytes = 0u64;
    for asset in &manifest.assets {
        let Some(member) = dir.member(&asset.path) else { return Err(BrushImportRefusal::MissingAsset); };
        if member.compressed_length.is_some() || member.length != asset.bytes { return Err(BrushImportRefusal::DamagedFile); }
        total_png_bytes = total_png_bytes.checked_add(asset.bytes).ok_or(BrushImportRefusal::TooManyAssets)?;
        expected_paths.insert(asset.path.clone());
    }
    if dir.members.len() != expected_paths.len() { return Err(BrushImportRefusal::DamagedFile); }
    budget.charge_assets(manifest.assets.len(), total_png_bytes)?;
    let mut assets = BTreeMap::new();
    for asset in &manifest.assets {
        check_cancelled(cancelled)?;
        let member = dir.member(&asset.path).unwrap().clone();
        let png = dir.read_member(input, &member, asset.bytes as usize).map_err(|_| BrushImportRefusal::DamagedFile)?;
        if sha256_hex(&png) != asset.sha256 { return Err(BrushImportRefusal::DamagedFile); }
        let decoded_bytes = match asset.kind {
            BrushAssetKind::Tip => { let (w, h, _) = stored_tip(&asset.id, &png).map_err(|_| BrushImportRefusal::InvalidImage)?; u64::from(w).saturating_mul(u64::from(h)) }
            BrushAssetKind::Texture => { let s = stored_paper(&asset.id, &png).map_err(|_| BrushImportRefusal::InvalidImage)?; u64::from(s.extent[0]).saturating_mul(u64::from(s.extent[1])) }
        };
        if decoded_bytes > budget.max_bytes { return Err(BrushImportRefusal::MemoryBudget); }
        assets.insert((asset.kind, asset.id.clone()), png);
    }
    Ok(ReadBrushArchive { manifest, assets, notes: Vec::new(), imported: ReadBrushes::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_files::classify::{classify_prefix, PrefixClass, WorkspaceFileKind};
    use layer_core::authored::PortableId;
    use layer_core::DefaultBrushPreset;
    use layer_ui::brush_library::{BrushLibraryOp, SetKey};
    use layer_ui::brush_pack::{BrushArchiveKind, BrushExportTarget, ImportPackFilePlan, PortableBrushRef, RestoreBackupMode};
    use layer_ui::{Localizer, PenInput, SavedBrushTexture, SavedBrushTip, Tool, ToolMemory, ToolSlotMemory, UiLanguage};
    use std::io::Cursor;

    fn sample_tip_and_texture() -> ((String, Vec<u8>), (String, Vec<u8>)) {
        let tip_pixels = vec![205u8; 24 * 24];
        let tip_id = layer_core::tip_masks::tip_identity(24, 24, &tip_pixels);
        let tip_png = layer_core::tip_masks::encode_tip_png(24, 24, &tip_pixels).unwrap();

        let interpretation = layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Gray,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new([16, 16], interpretation, 1 << 20).unwrap();
        for y in 0..16u8 {
            builder.push_row(&[y.wrapping_mul(11); 16]).unwrap();
        }
        let mut tex_source = builder.finish().unwrap();
        tex_source.resolution = Some(layer_core::ImageResolution::ppi(300));
        let tex_id = layer_ui::paper_library::paper_identity(&tex_source).unwrap();
        let tex_png = layer_core::paper::encode_png(&tex_source).unwrap();
        ((tip_id, tip_png), (tex_id, tex_png))
    }

    #[test]
    fn capybrushes_pack_and_backup_round_trip_with_curves_tips_textures_overrides_and_tiles() {
        let loc = Localizer::shared(UiLanguage::English);
        let ((tip_id, tip_png), (tex_id, tex_png)) = sample_tip_and_texture();
        let mut tools = ToolMemory::default();
        let mut slots = ToolSlotMemory::default();
        let pb = DefaultBrushPreset::Paintbrush as u32;
        let own_id = tools.duplicate(pb, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: own_id, name: "Dry Inker".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let own_uid = tools.ensure_brush_uid(own_id).unwrap();
        let curve = vec![[0.0, 0.0], [0.35, 0.72], [1.0, 1.0]];
        tools.set_override(own_id, "size@pressure", 0.73, &loc).unwrap();
        tools.set_override(own_id, "flow@pressure", 0.3, &loc).unwrap();
        tools.curves.entry(own_id).or_default().insert(PenInput::Pressure.into(), layer_ui::CurveChoice::Points(curve.clone()));
        tools.tips.insert(own_id, SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_id) });
        tools.textures.insert(own_id, SavedBrushTexture::Image { asset: layer_core::paper::paper_asset_id(&tex_id) });
        tools.set_override(DefaultBrushPreset::Pencil as u32, "size", 24.0, &loc).unwrap();
        let set_receipt = BrushLibraryOp::NewSet { tool: Tool::Brush }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let set_key = set_receipt.target_set.unwrap();
        let SetKey::Own(set_id) = set_key else { panic!("expected own set") };
        BrushLibraryOp::RenameSet { set: set_key, name: "Studio Inks".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let set_uid = tools.ensure_set_uid(set_id).unwrap();
        BrushLibraryOp::MoveBrushes { ids: vec![own_id], destination: set_key, index: None }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        BrushLibraryOp::SetPin { id: own_id, pinned: true }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();

        let load_png = |kind: BrushAssetKind, id: &str| -> Result<Vec<u8>, BrushImportRefusal> {
            match (kind, id) {
                (BrushAssetKind::Tip, i) if i == tip_id => Ok(tip_png.clone()),
                (BrushAssetKind::Texture, i) if i == tex_id => Ok(tex_png.clone()),
                _ => Err(BrushImportRefusal::MissingAsset),
            }
        };

        let pack_manifest = tools
            .capture_brush_pack(&BrushExportTarget::Set { set: SetKey::Own(set_id) }, &loc)
            .unwrap();
        let mut pack_bytes = Vec::new();
        write_capybrushes(&mut pack_bytes, &pack_manifest, load_png).unwrap();

        let mut budget = BrushJobBudget::for_process();
        let cancelled = AtomicBool::new(false);
        let decoded_pack = read_capybrushes(&mut Cursor::new(&pack_bytes), &mut budget, &cancelled).unwrap();
        assert_eq!(decoded_pack.manifest.kind, BrushArchiveKind::Pack);
        assert_eq!(decoded_pack.manifest.sets.len(), 1);
        assert_eq!(decoded_pack.manifest.brushes.len(), 1);
        let brush = &decoded_pack.manifest.brushes[0];
        assert_eq!(brush.uid, own_uid);
        assert_eq!(brush.settings.get("size@pressure"), Some(&0.73));
        assert_eq!(brush.settings.get("flow@pressure"), Some(&0.3));
        assert_eq!(brush.curves.get(&PenInput::Pressure.into()), Some(&layer_ui::CurveChoice::Points(curve.clone())));
        assert_eq!(decoded_pack.assets.len(), 2);

        let backup_manifest = tools
            .capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc)
            .unwrap();
        let mut backup_bytes = Vec::new();
        write_capybrushes(&mut backup_bytes, &backup_manifest, load_png).unwrap();
        let decoded_backup = read_capybrushes(&mut Cursor::new(&backup_bytes), &mut BrushJobBudget::for_process(), &cancelled).unwrap();
        assert_eq!(decoded_backup.manifest.kind, BrushArchiveKind::Backup);
        assert_eq!(decoded_backup.manifest.pins, vec![PortableBrushRef::Own(own_uid)]);
        assert!(decoded_backup.manifest.sets.iter().any(|s| s.uid == set_uid));
        assert!(decoded_backup.manifest.overrides.iter().any(|o| o.target == PortableBrushRef::Builtin(DefaultBrushPreset::Pencil)));

        assert_eq!(classify_prefix(&pack_bytes, "renamed.zip"), PrefixClass::BrushArchive);
        assert_eq!(classify_prefix(&backup_bytes, "renamed.bin"), PrefixClass::BrushArchive);
    }

    #[test]
    fn every_beta_brush_file_brings_its_brushes_back_as_they_were() {
        let loc = Localizer::shared(UiLanguage::English);
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.2.0-beta");
        let library = layer_ui::EditingState::restore(&std::fs::read_to_string(folder.join("library.json")).unwrap(), &loc).tools;
        let painted = |tools: &ToolMemory| -> BTreeMap<String, layer_core::BrushSnapshot> {
            let saved = serde_json::to_value(tools).unwrap();
            let brushes = saved["brushes"].as_object().unwrap().iter();
            brushes.map(|(id, own)| (own["name"].as_str().unwrap().to_owned(), tools.brush(id.parse().unwrap()).unwrap())).collect()
        };
        let before = painted(&library);
        let mut seen = BTreeSet::new();
        for (name, version) in [("version-1", 1), ("version-2", 2), ("version-3", 3), ("version-4", 4), ("backup", 4)] {
            let mut file = std::fs::File::open(folder.join(name).with_extension("capybrushes")).unwrap();
            let manifest = read_capybrushes(&mut file, &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap_or_else(|why| panic!("{name}: {why:?}")).manifest;
            assert_eq!(manifest.version, version, "{name}");
            let mut tools = ToolMemory::default();
            let op = if name == "backup" {
                BrushLibraryOp::RestoreBackup { manifest: Box::new(manifest), mode: RestoreBackupMode::Replace }
            } else {
                BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: name.into(), manifest, notes: Vec::new() }], skipped: Vec::new() }
            };
            op.apply(&mut tools, &mut ToolSlotMemory::default(), &loc).unwrap();
            let after = painted(&tools);
            assert!(name != "backup" || after.keys().eq(before.keys()));
            for (brush, after) in after {
                assert!(after == before[&brush], "{name}: {brush}");
                if name != "backup" { seen.insert(brush); }
            }
        }
        assert!(seen.iter().eq(before.keys()));
    }

    #[test]
    fn capybrushes_rejects_duplicate_uids_duplicate_keys_tampered_assets_and_classifies_other_formats() {
        let uid = PortableId::random();
        let dup_brushes = serde_json::json!({
            "format": "capy.brushes",
            "version": 1,
            "kind": "pack",
            "brushes": [
                { "uid": uid, "base": "builtin:Paintbrush", "name": "One" },
                { "uid": uid, "base": "builtin:Paintbrush", "name": "Two" }
            ]
        });
        assert_eq!(
            parse_manifest_strict(&serde_json::to_vec(&dup_brushes).unwrap()),
            Err(layer_ui::brush_pack::ManifestError::DuplicateBrushUid)
        );

        let dup_json_key = br#"{"format":"capy.brushes","version":1,"kind":"pack","name":"A","name":"B"}"#;
        assert_eq!(
            parse_manifest_strict(dup_json_key),
            Err(layer_ui::brush_pack::ManifestError::DuplicateKey)
        );

        let loc = Localizer::shared(UiLanguage::English);
        let ((tip_id, tip_png), _) = sample_tip_and_texture();
        let mut tools = ToolMemory::default();
        let mut slots = ToolSlotMemory::default();
        let own_id = tools.duplicate(DefaultBrushPreset::Paintbrush as u32, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: own_id, name: "Leaf".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        tools.ensure_brush_uid(own_id);
        tools.tips.insert(own_id, SavedBrushTip::Image { asset: layer_core::tip_masks::tip_asset_id(&tip_id) });
        let manifest = tools.capture_brush_pack(&BrushExportTarget::Brush { id: own_id }, &loc).unwrap();
        let mut bytes = Vec::new();
        write_capybrushes(&mut bytes, &manifest, |_, _| Ok(tip_png.clone())).unwrap();
        let mut tiny_budget = BrushJobBudget::for_process().with_max_bytes(16);
        assert!(read_capybrushes(&mut Cursor::new(&bytes), &mut tiny_budget, &AtomicBool::new(false)).is_err());

        let mut corrupted = bytes.clone();
        if let Some(pos) = corrupted.windows(4).rposition(|w| w == b"IDAT") {
            corrupted[pos + 4] ^= 0xff;
        }
        assert!(read_capybrushes(&mut Cursor::new(&corrupted), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).is_err());

        let sqlite = b"SQLite format 3\0xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
        assert_eq!(classify_prefix(sqlite, "notes.db"), PrefixClass::Other);
        assert_eq!(classify_prefix(sqlite, "fake.capybrushes"), PrefixClass::BrushArchive);
        assert!(read_capybrushes(&mut Cursor::new(sqlite), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).is_err());

        let ws_json = br#"{"format":"capycanvas-workspace","version":3,"kind":"workspace_backup"}"#;
        assert_eq!(classify_prefix(ws_json, "backup.json"), PrefixClass::WorkspacePackage(WorkspaceFileKind::WorkspaceBackup));
        let tb_json = br#"{"format":"capycanvas-workspace","version":3,"kind":"toolbar"}"#;
        assert_eq!(classify_prefix(tb_json, "bar.capytoolbar"), PrefixClass::WorkspacePackage(WorkspaceFileKind::Toolbar));

        let mut drawing_zip = Vec::new();
        let mut mime = Cursor::new(layer_core::package::archive::MIMETYPE);
        let mut mjson = Cursor::new(&b"{}"[..]);
        write_archive(
            &mut drawing_zip,
            &mut [
                InputMember {
                    name: "mimetype",
                    length: layer_core::package::archive::MIMETYPE.len() as u64,
                    crc32: crc32(layer_core::package::archive::MIMETYPE),
                    input: &mut mime,
                },
                InputMember { name: "manifest.json", length: 2, crc32: crc32(b"{}"), input: &mut mjson },
            ],
            1024,
        )
        .unwrap();
        assert_eq!(classify_prefix(&drawing_zip, "art.zip"), PrefixClass::Drawing);
        assert_eq!(classify_prefix(b"\x89PNG\r\n\x1a\nxxxx", "photo.png"), PrefixClass::Image);
    }
}
