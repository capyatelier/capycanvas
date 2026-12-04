//! Stateless preferences work; Swift owns serial I/O and atomic publication.
use super::*;

/// # Safety
/// Worker only. Borrows NUL-terminated action JSON and count readable bytes.
/// Returns owned shared profile-library result/error JSON; storage stays native.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_profile_library(request: *const c_char, bytes: *const u8, count: usize) -> u64 {
    let result = (|| -> Result<serde_json::Value, String> {
        let (localization, action) = control_request::<layer_ui::profile_library::ProfileLibraryAction>(&unsafe { read_title(request) }?)?;
        // The storage adapter reads one extra byte to detect an oversized file.
        // Inspect turns that shared validation failure into an unavailable row.
        if count > layer_ui::profile_library::PROFILE_READ_LIMIT + 1 { return Err(layer_ui::ColorFeatureError::ProfileReadLimit.profile_message(&localization)); }
        let bytes = if count == 0 { &[] } else {
            if bytes.is_null() { return Err("Profile bytes are unavailable".into()); }
            unsafe { std::slice::from_raw_parts(bytes, count) }
        };
        action.execute_localized(bytes, &localization).map_err(|reason| reason.profile_message(&localization))
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"error":error})).to_string()).map_or(0,handles::text)
}

/// # Safety
/// Worker only. Borrows NUL-terminated request JSON and count readable bytes.
/// Encoded export bytes are written to output at its current offset when it is
/// not -1. Returns owned metadata/error JSON; the host publishes files atomically.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_palette_file(request: *const c_char, bytes: *const u8, count: usize, output: i32) -> u64 {
    let result = (|| -> Result<serde_json::Value, String> {
        if count > layer_ui::ColorLibrary::MAX_IMPORT_BYTES + 1 { return Err("Palette files must be at most 1 MB".into()); }
        let bytes = if count == 0 { &[][..] } else {
            if bytes.is_null() { return Err("Palette bytes are unavailable".into()); }
            unsafe { std::slice::from_raw_parts(bytes, count) }
        };
        let request = serde_json::from_str(&unsafe { read_title(request) }?).map_err(|e| e.to_string())?;
        let (metadata, encoded) = layer_ui::palette_file(request, bytes)?;
        if output >= 0 && !encoded.is_empty() {
            let mut file = ManuallyDrop::new(unsafe { File::from_raw_fd(output) });
            file.write_all(&encoded).map_err(|e| e.to_string())?;
        }
        Ok(metadata)
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"error":error})).to_string()).map_or(0,handles::text)
}

/// # Safety
/// Worker only. Borrows descriptors at offset zero and NUL-terminated JSON.
/// input may be -1 for defaults; changed preferences require a temporary output.
/// Returns owned view/error JSON. The host publishes output only after success.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_export_presets(input: i32, output: i32, request: *const c_char, color: *const c_char) -> u64 {
    let result = (|| -> Result<serde_json::Value, String> {
        let (localization, request): (_, serde_json::Value) = control_request(&unsafe { read_title(request) }?)?;
        let bytes = if input < 0 { Vec::new() } else {
            let file = ManuallyDrop::new(unsafe { File::from_raw_fd(input) });
            let mut bytes = Vec::new();
            (&*file).take(layer_ui::ExportPresets::MAX_FILE_BYTES as u64 + 1)
                .read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            bytes
        };
        if request["type"] == "replace" && !bytes.is_empty() {
            layer_ui::ExportPresets::decode(&bytes).map_err(|reason| reason.preset_message(&localization))?;
        }
        if request["type"] == "read" { return Ok(serde_json::json!({"bytes": bytes})); }
        if request["type"] == "replace" {
            let expected: Vec<u8> = serde_json::from_value(request["expected"].clone()).map_err(|e| e.to_string())?;
            let next: Vec<u8> = serde_json::from_value(request["next"].clone()).map_err(|e| e.to_string())?;
            let encoded = layer_ui::ExportPresets::replace_encoded(&bytes, &expected, &next).map_err(|reason| reason.preset_message(&localization))?;
            if output < 0 { return Err("No export preferences output is open".into()); }
            let mut file = ManuallyDrop::new(unsafe { File::from_raw_fd(output) });
            file.write_all(encoded).map_err(|e| e.to_string())?;
            return Ok(serde_json::json!({"changed": true}));
        }
        let mut library = layer_ui::ExportPresets::restore(&bytes);
        let request = serde_json::from_value(request).map_err(|e| e.to_string())?;
        let color = serde_json::from_str(&unsafe { read_title(color) }?).map_err(|e| e.to_string())?;
        let mut view = library.operate(request, color).map_err(|reason| reason.preset_message(&localization))?;
        view.localize_names(color, &localization);
        if view.changed {
            if output < 0 { return Err("No export preferences output is open".into()); }
            let mut file = ManuallyDrop::new(unsafe { File::from_raw_fd(output) });
            file.write_all(&library.encode().map_err(|reason| reason.preset_message(&localization))?).map_err(|e| e.to_string())?;
        }
        serde_json::to_value(view).map_err(|e| e.to_string())
    })();
    CString::new(result.unwrap_or_else(|error| serde_json::json!({"error":error})).to_string()).map_or(0,handles::text)
}
