use layer_core::package::archive::{BRUSHES_MIMETYPE, MIMETYPE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceFileKind { WorkspaceBackup, Toolbar }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefixClass { BrushArchive, Drawing, WorkspacePackage(WorkspaceFileKind), Other }

fn is_ext(name: &str, exts: &[&str]) -> bool {
    std::path::Path::new(name).extension().and_then(|e| e.to_str()).is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn first_zip_stored_mimetype(prefix: &[u8]) -> Option<&[u8]> {
    if prefix.len() < 30 || &prefix[..4] != b"PK\x03\x04" || u16::from_le_bytes(prefix[8..10].try_into().ok()?) != 0 { return None; }
    let data_len = u32::from_le_bytes(prefix[18..22].try_into().ok()?) as usize;
    let name_len = u16::from_le_bytes(prefix[26..28].try_into().ok()?) as usize;
    let extra_len = u16::from_le_bytes(prefix[28..30].try_into().ok()?) as usize;
    let name_end = 30usize.checked_add(name_len)?;
    if prefix.get(30..name_end) != Some(b"mimetype".as_slice()) { return None; }
    let start = name_end.checked_add(extra_len)?;
    prefix.get(start..start.checked_add(data_len)?)
}

fn detect_workspace_header(bytes: &[u8]) -> Option<WorkspaceFileKind> {
    let trimmed = std::str::from_utf8(bytes).ok()?.trim_start();
    if !trimmed.starts_with('{') || !trimmed.contains("\"capycanvas-workspace\"") { return None; }
    if trimmed.contains("\"workspace_backup\"") { Some(WorkspaceFileKind::WorkspaceBackup) }
    else if trimmed.contains("\"toolbar\"") { Some(WorkspaceFileKind::Toolbar) }
    else { None }
}

pub fn classify_prefix(prefix: &[u8], file_name: &str) -> PrefixClass {
    if prefix.starts_with(b"PK\x03\x04") {
        if let Some(mime) = first_zip_stored_mimetype(prefix) {
            if mime == BRUSHES_MIMETYPE { return PrefixClass::BrushArchive; }
            if mime == MIMETYPE { return PrefixClass::Drawing; }
        }
        return if is_ext(file_name, &["capybrushes"]) { PrefixClass::BrushArchive } else { PrefixClass::Other };
    }
    if prefix.starts_with(b"SQLite format 3\0") {
        return if is_ext(file_name, &["capybrushes"]) { PrefixClass::BrushArchive } else { PrefixClass::Other };
    }
    if let Some(kind) = detect_workspace_header(prefix) { return PrefixClass::WorkspacePackage(kind); }
    if is_ext(file_name, &["capybrushes"]) { PrefixClass::BrushArchive } else { PrefixClass::Other }
}
