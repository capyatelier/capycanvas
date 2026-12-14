use super::{procreate, sqlite};
use layer_core::package::archive::{BRUSHES_MIMETYPE, MIMETYPE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceFileKind { WorkspaceBackup, Toolbar }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrushFileFormat { CapyBrushes, Abr, Sut, Procreate }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefixClass { BrushArchive, Drawing, LayeredDrawing, Image, WorkspacePackage(WorkspaceFileKind), Other }

pub fn sqlite_schema_prefix_len(prefix: &[u8]) -> Option<usize> {
    if prefix.len() < 18 || &prefix[..16] != b"SQLite format 3\0" { return None; }
    let raw = u16::from_be_bytes([prefix[16], prefix[17]]);
    let page_size = if raw == 1 { 65_536 } else { usize::from(raw) };
    if page_size < 512 || !page_size.is_power_of_two() || prefix.len() >= page_size {
        return None;
    }
    Some(page_size)
}

fn has_image_magic(prefix: &[u8]) -> bool {
    prefix.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || prefix.starts_with(&[0xFF, 0xD8, 0xFF])
        || (prefix.len() >= 12 && &prefix[0..4] == b"RIFF" && &prefix[8..12] == b"WEBP")
        || prefix.starts_with(b"II*\0")
        || prefix.starts_with(b"MM\0*")
        || prefix.starts_with(b"II+\0")
        || prefix.starts_with(b"MM\0+")
        || layer_color::photo::has_camera_raw_signature(prefix)
        || prefix.starts_with(b"GIF87a")
        || prefix.starts_with(b"GIF89a")
        || prefix.starts_with(b"BM")
        || (prefix.len() >= 12 && &prefix[4..8] == b"ftyp")
        || prefix.starts_with(&[0x76, 0x2F, 0x31, 0x01])
        || prefix.starts_with(&[0xFF, 0x0A])
        || prefix.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A])
}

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

pub fn looks_like_abr(prefix: &[u8]) -> bool {
    if prefix.len() < 10 { return false; }
    let version = u16::from_be_bytes([prefix[0], prefix[1]]);
    match version {
        1 | 2 => {
            let count = u16::from_be_bytes([prefix[2], prefix[3]]);
            if count == 0 { return false; }
            let mut at = 4usize;
            for _ in 0..count.min(4) {
                let Some(rest) = prefix.get(at..) else { break };
                if rest.len() < 6 { break; }
                let ty = u16::from_be_bytes([rest[0], rest[1]]);
                let len = u32::from_be_bytes([rest[2], rest[3], rest[4], rest[5]]) as usize;
                if matches!(ty, 1 | 2) && (12..=(128 << 20)).contains(&len) { return true; }
                let Some(next) = at.checked_add(6).and_then(|p| p.checked_add(len)) else { break };
                at = next;
            }
            false
        }
        6..=10 => {
            let subver = u16::from_be_bytes([prefix[2], prefix[3]]);
            if !matches!(subver, 1 | 2) || prefix.get(4..8) != Some(b"8BIM".as_slice()) { return false; }
            matches!(prefix.get(8..12), Some(b"samp" | b"patt" | b"desc" | b"phry" | b"lPdc"))
        }
        _ => false,
    }
}

pub fn detect_brush_format(bytes: &[u8], file_name: &str) -> Option<BrushFileFormat> {
    if bytes.starts_with(b"PK\x03\x04") {
        if let Some(mime) = first_zip_stored_mimetype(bytes) {
            if mime == BRUSHES_MIMETYPE { return Some(BrushFileFormat::CapyBrushes); }
            if mime == MIMETYPE { return None; }
        }
        if procreate::looks_like_procreate_zip_prefix(bytes) || is_ext(file_name, &["brush", "brushset"]) {
            return Some(BrushFileFormat::Procreate);
        }
        return is_ext(file_name, &["capybrushes"]).then_some(BrushFileFormat::CapyBrushes);
    }
    if bytes.starts_with(b"SQLite format 3\0") {
        if sqlite::has_csp_schema(bytes) || is_ext(file_name, &["sut", "sutg", "clip"]) {
            return Some(BrushFileFormat::Sut);
        }
        return is_ext(file_name, &["capybrushes"]).then_some(BrushFileFormat::CapyBrushes);
    }
    if bytes.starts_with(b"8BPS") || bytes.starts_with(b"CSFCHUNK") { return None; }
    if looks_like_abr(bytes) { return Some(BrushFileFormat::Abr); }
    if is_ext(file_name, &["capybrushes"]) { Some(BrushFileFormat::CapyBrushes) }
    else if is_ext(file_name, &["abr"]) { Some(BrushFileFormat::Abr) }
    else if is_ext(file_name, &["sut", "sutg"]) { Some(BrushFileFormat::Sut) }
    else if is_ext(file_name, &["brush", "brushset"]) { Some(BrushFileFormat::Procreate) }
    else { None }
}

pub fn classify_prefix(prefix: &[u8], file_name: &str) -> PrefixClass {
    if prefix.starts_with(b"PK\x03\x04") {
        if let Some(mime) = first_zip_stored_mimetype(prefix) {
            if mime == BRUSHES_MIMETYPE { return PrefixClass::BrushArchive; }
            if mime == MIMETYPE { return PrefixClass::Drawing; }
        }
        return if procreate::looks_like_procreate_zip_prefix(prefix)
            || is_ext(file_name, &["capybrushes", "brush", "brushset"])
        {
            PrefixClass::BrushArchive
        } else {
            PrefixClass::Other
        };
    }
    if prefix.starts_with(b"8BPS") || prefix.starts_with(b"CSFCHUNK") { return PrefixClass::LayeredDrawing; }
    if let Some(kind) = detect_workspace_header(prefix) { return PrefixClass::WorkspacePackage(kind); }
    if detect_brush_format(prefix, file_name).is_some() { return PrefixClass::BrushArchive; }
    if has_image_magic(prefix) { return PrefixClass::Image; }
    PrefixClass::Other
}
