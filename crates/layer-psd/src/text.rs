pub(crate) mod export;
pub(crate) mod import;
#[cfg(test)]
mod tests;

use psd_format::{
    LayerRecord, PsdFile, VersionedDescriptor,
    descriptor::Value as DescriptorValue,
    engine_data::{self, Value},
};
use std::collections::BTreeSet;

const FORCED_LINE: char = '\u{2028}';
const PATH_REVERSED: u8 = 1;
const SYNTHESIS_BOLD: u8 = 1;
const SYNTHESIS_ITALIC: u8 = 2;
const UNDERLINE: u8 = 1;
const STRIKETHROUGH: u8 = 4;

pub fn extract_text_fonts(rec: &LayerRecord, file: &PsdFile) -> Vec<String> {
    let mut fonts = BTreeSet::new();
    let global_fonts = extract_global_txt2_fonts(file);

    for key in [b"TySh", b"tySh"] {
        let Some(block) = rec.block(key) else {
            continue;
        };
        if let Some(engine_bytes) = extract_tysh_engine_data(&block.data)
            && let Ok(root) = engine_data::parse(&engine_bytes)
        {
            collect_fonts_from_engine(&root, &global_fonts, &mut fonts);
        }
    }

    fonts.into_iter().collect()
}

fn extract_global_txt2_fonts(file: &PsdFile) -> Vec<String> {
    let Some(block) = file.global_block(b"Txt2") else {
        return Vec::new();
    };
    let Ok(root) = engine_data::parse(&block.data) else {
        return Vec::new();
    };
    read_font_set(&root)
}

fn extract_tysh_engine_data(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 56 {
        return None;
    }
    let version = u16::from_be_bytes([data[0], data[1]]);
    if version != 1 {
        return None;
    }
    let text_version = u16::from_be_bytes([data[50], data[51]]);
    if text_version != 50 {
        return None;
    }
    let (vd, _) = VersionedDescriptor::parse_prefix(&data[52..]).ok()?;
    match vd.descriptor.get("EngineData") {
        Some(DescriptorValue::RawData(bytes)) => Some(bytes.clone()),
        Some(DescriptorValue::Text(s)) => Some(s.to_string_lossy().into_bytes()),
        _ => None,
    }
}

fn collect_fonts_from_engine(
    root: &Value,
    global_fonts: &[String],
    out: &mut BTreeSet<String>,
) {
    let local_fonts = read_font_set(root);
    let table = if !local_fonts.is_empty() {
        &local_fonts
    } else {
        global_fonts
    };

    let mut used_indices = BTreeSet::new();
    if let Some(runs) = root
        .get("EngineDict")
        .and_then(|v| v.get("StyleRun"))
        .and_then(|v| v.get("RunArray"))
        .and_then(Value::as_array)
    {
        for run in runs {
            if let Some(idx) = run
                .get("StyleSheet")
                .and_then(|v| v.get("StyleSheetData"))
                .and_then(|v| v.get("Font"))
                .and_then(Value::as_i64)
                && idx >= 0
            {
                used_indices.insert(idx as usize);
            }
        }
    }

    if let Some(sheets) = root
        .get("ResourceDict")
        .and_then(|v| v.get("StyleSheetSet"))
        .and_then(Value::as_array)
    {
        for sheet in sheets {
            if let Some(idx) = sheet
                .get("StyleSheetData")
                .and_then(|v| v.get("Font"))
                .and_then(Value::as_i64)
                && idx >= 0
            {
                used_indices.insert(idx as usize);
            }
        }
    }

    if used_indices.is_empty() {
        for name in table {
            if !name.is_empty() {
                out.insert(name.clone());
            }
        }
    } else {
        for idx in used_indices {
            if let Some(name) = table.get(idx)
                && !name.is_empty()
            {
                out.insert(name.clone());
            }
        }
        if out.is_empty() {
            for name in table {
                if !name.is_empty() {
                    out.insert(name.clone());
                }
            }
        }
    }
}

fn read_font_set(root: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for path in [
        &["ResourceDict", "FontSet"][..],
        &["DocumentResources", "FontSet"][..],
    ] {
        let mut cursor = Some(root);
        for key in path {
            cursor = cursor.and_then(|v| v.get(key));
        }
        if let Some(array) = cursor.and_then(Value::as_array) {
            for entry in array {
                let name = entry
                    .get("Name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                out.push(name);
            }
            if !out.is_empty() {
                break;
            }
        }
    }
    out
}
